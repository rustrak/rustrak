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
    let token = req
        .headers()
        .get("private-token")
        .unwrap()
        .to_str()
        .unwrap();
    assert!(matches!(
        token,
        "fixture" | "replacement" | "readonly" | "changed" | "limited"
    ));
    if token == "changed" && path == "/api/v4/user" {
        return HttpResponse::Ok().json(json!({"id":11,"username":"bot","state":"active"}));
    }
    if token == "readonly" && path == "/api/v4/personal_access_tokens/self" {
        return HttpResponse::Ok()
            .json(json!({"user_id":10,"active":true,"revoked":false,"scopes":["read_api"]}));
    }
    if token == "limited" && path.starts_with("/api/v4/projects/43") {
        return HttpResponse::Forbidden().finish();
    }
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
        ("GET", "/api/v4/personal_access_tokens/self") => {
            ok(json!({"user_id":10,"active":true,"revoked":false,"scopes":["api"]}))
        }
        ("GET", "/api/v4/user") => ok(json!({"id":10,"username":"bot","state":"active"})),
        ("GET", "/api/v4/projects/42") => ok(repo),
        ("GET", "/api/v4/projects/43") => ok(
            json!({"id":43,"path_with_namespace":"team/sub/group/api","default_branch":"main","visibility":"private"}),
        ),
        ("GET", "/api/v4/projects/43/members/all/10") => ok(member(10, "bot")),
        ("GET", "/api/v4/projects/43/members/all/20") => ok(member(20, "dev")),
        ("GET", "/api/v4/projects/43/members/all") => ok(json!([member(20, "dev")])),
        ("GET", "/api/v4/projects/43/issues/12") => ok(
            json!({"id":8112,"iid":12,"project_id":43,"title":"API","state":"opened","confidential":false,"updated_at":"2026-04-02T11:00:00Z"}),
        ),
        ("GET", "/api/v4/projects/43/issues/13") => {
            ok(json!({"iid":13,"project_id":43,"state":"opened","confidential":true}))
        }
        ("GET", "/api/v4/projects/43/issues/14") => ok(
            json!({"iid":14,"project_id":43,"state":"opened","confidential":false,"type":"MergeRequest"}),
        ),
        ("GET", "/api/v4/projects/43/issues/15") => {
            ok(json!({"iid":15,"project_id":42,"state":"opened","confidential":false}))
        }
        ("GET", path) if path.starts_with("/api/v4/projects/1") => {
            let id = path.split('/').nth(4).unwrap().parse::<i64>().unwrap();
            if path.ends_with("/members/all/10") {
                ok(member(10, "bot"))
            } else {
                ok(
                    json!({"id":id,"path_with_namespace":format!("batch/project-{id}"),"default_branch":"main","visibility":"private"}),
                )
            }
        }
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
    signed(event, data, id, now, 1)
}

fn signed(event: &str, data: Value, id: &str, now: i64, key: u8) -> test::TestRequest {
    let body = data.to_string();
    let mut mac = Hmac::<Sha256>::new_from_slice(&[key; 32]).unwrap();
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
    assert_eq!(created.body["description"], "Text\n /close");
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
    assert!(note.contains("@dev") && note.contains("\n /assign") && !note.contains("example.test"));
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
    let token = token(&db).await;
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    let status = request!(app, token, get, "/api/gitlab", json!({}), 200);
    request!(
        app,
        token,
        patch,
        "/api/gitlab",
        json!({"version":status["version"],"projects":[credentials(43,2)]}),
        200
    );
    request!(
        app,
        token,
        post,
        &format!(
            "/api/projects/{}/issues/{}/gitlab/links",
            project.id, issue.id
        ),
        json!({"reference":"team/sub/group/api#12"}),
        201
    );
    let before = fake.calls().len();
    let note = hello
        .call(
            project.id,
            json!({"op":"gitlab-comment","issue":issue.id,"text":"Follow up"}),
        )
        .await;
    assert_eq!(note[0]["number"], 7);
    assert_eq!(note.as_array().unwrap().len(), 1);
    assert!(
        !fake.calls()[before..]
            .iter()
            .any(|c| c.path.contains("/projects/43/"))
    );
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
    // Newest first: the Gitea migration rebuilt GitLab's outbox.
    #[cfg(feature = "sqlite")]
    let gitea = include_str!("../../migrations/sqlite/20270115000000_gitea.down.sql");
    #[cfg(feature = "postgres")]
    let gitea = include_str!("../../migrations/postgres/20270115000000_gitea.down.sql");
    sqlx::raw_sql(gitea).execute(&db.pool).await.unwrap();
    #[cfg(feature = "sqlite")]
    let [down, up] = [
        include_str!("../../migrations/sqlite/20270101000000_gitlab.down.sql"),
        include_str!("../../migrations/sqlite/20270101000000_gitlab.up.sql"),
    ];
    #[cfg(feature = "postgres")]
    let [down, up] = [
        include_str!("../../migrations/postgres/20270101000000_gitlab.down.sql"),
        include_str!("../../migrations/postgres/20270101000000_gitlab.up.sql"),
    ];
    for script in [down, up, down, up] {
        sqlx::raw_sql(script).execute(&db.pool).await.unwrap();
    }
    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM gitlab_active_targets t JOIN gitlab_links l ON l.binding=t.binding",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();
    assert_eq!(count, 0);
}

/// Work waiting when the server is upgraded, or taken back, still goes out.
#[actix_web::test]
async fn the_gitea_migration_keeps_what_waits_for_gitlab() {
    let run = AutoCreate::new().await;
    let db = &run.db;
    let token = token(db).await;
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    let input = json!({"reference":"7"});
    request!(app, token, post, &run.link_path(), input, 201);
    crate::common::eventually(|| async {
        sqlx::query_scalar::<_, bool>("SELECT NOT EXISTS(SELECT 1 FROM repository_outbox)")
            .fetch_one(&db.pool)
            .await
            .unwrap()
            .then_some(())
    })
    .await;
    sqlx::query(
        "INSERT INTO repository_outbox(issue_id,source_binding,gitlab_link,kind,value,attempts,next_attempt)
         SELECT l.issue_id,l.binding,l.id,'comment','Hi',3,12 FROM gitlab_links l",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    // One for Gitea has nowhere to go in the older release.
    sqlx::query(
        "INSERT INTO gitea_links(issue_id,web_url,repo_id,repo_full_name,number,title,url,state,created_at)
         VALUES($1,'https://git.example.com',42,'acme/web',7,'Bug','url','open',$2)",
    )
    .bind(run.issue.id)
    .bind(chrono::Utc::now())
    .execute(&db.pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO repository_outbox(issue_id,gitea_link,kind,value)
         SELECT issue_id,id,'comment','Hi' FROM gitea_links",
    )
    .execute(&db.pool)
    .await
    .unwrap();
    #[cfg(feature = "sqlite")]
    let [down, up] = [
        include_str!("../../migrations/sqlite/20270115000000_gitea.down.sql"),
        include_str!("../../migrations/sqlite/20270115000000_gitea.up.sql"),
    ];
    #[cfg(feature = "postgres")]
    let [down, up] = [
        include_str!("../../migrations/postgres/20270115000000_gitea.down.sql"),
        include_str!("../../migrations/postgres/20270115000000_gitea.up.sql"),
    ];
    for (script, table) in [
        (
            down,
            "SELECT kind,value,attempts,next_attempt FROM gitlab_outbox",
        ),
        (
            up,
            "SELECT kind,value,attempts,next_attempt FROM repository_outbox",
        ),
    ] {
        sqlx::raw_sql(script).execute(&db.pool).await.unwrap();
        let rows: Vec<(String, String, i32, i64)> =
            sqlx::query_as(table).fetch_all(&db.pool).await.unwrap();
        assert_eq!(rows, [("comment".into(), "Hi".into(), 3, 12)]);
    }
}

/// A GitLab delivery relays to the Gitea issue linked to the same error, and
/// Gitea's to GitLab's.
#[actix_web::test]
async fn gitlab_and_gitea_relay_to_each_other() {
    use super::gitea_test as tea;
    let w = tea::World::new().await;
    let fake = FakeGitLab::start().await;
    configure(&w.db, &fake, w.project.id, json!({"gitlab_project_id":42})).await;
    let secret = w.connect(json!({})).await;
    let issue = w.linked().await;
    let app = crate::common::app_with_config(&w.db.pool, test_config()).await;
    let links = w.path(&format!("/issues/{}/gitlab/links", issue.id));
    request!(app, w.token, post, &links, json!({"reference":"7"}), 201);
    let closed = json!({
        "object_kind":"issue","project":{"id":42},"user":{"id":20},
        "object_attributes":{"id":9001,"iid":7,"project_id":42,"action":"close",
            "state":"closed","confidential":false}
    });
    let res = test::call_service(&app, hook("Issue Hook", closed, "relay").to_request()).await;
    assert_eq!(res.status(), 204);
    w.gitea.state(7, "closed").await;
    w.drained().await;

    w.gitea.edit(7, json!({"state":"open"}));
    let reopened = tea::hook("issues", &tea::issue_hook("reopened", 7), &secret);
    assert_eq!(w.send(reopened).await, 204);
    w.drained().await;
    let put = fake
        .calls()
        .into_iter()
        .rfind(|c| c.method == "PUT")
        .unwrap();
    assert_eq!(put.body, json!({"state_event":"reopen"}));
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
            // A relay is still running after its write until its row is gone.
            let drained: bool =
                sqlx::query_scalar("SELECT NOT EXISTS(SELECT 1 FROM repository_outbox)")
                    .fetch_one(&db.pool)
                    .await
                    .unwrap();
            (drained
                && github.issue_writes().len() >= before.0 + hub.as_slice().len()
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
async fn an_older_issue_delivery_cannot_undo_a_newer_one() {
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
    for (event, id) in [(new, "new"), (old, "old")] {
        let response = test::call_service(&app, hook("Issue Hook", event, id).to_request()).await;
        assert_eq!(response.status(), 204);
    }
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
        mirror().await.unwrap();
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
    // Deliveries can arrive out of order: the later rename comes first.
    send(rename, "rename").await;
    let during = link().await;
    send(close.clone(), "close").await;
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
async fn a_sent_opening_only_reconciles_the_bound_projects_bot_issue() {
    let run = AutoCreate::new().await;
    // No budget left: the POST may have reached GitLab.
    sqlx::query(
        "INSERT INTO gitlab_openings(binding,issue_id,marker)
        SELECT binding,$1,'sent' FROM gitlab_repositories WHERE project_id=$2",
    )
    .bind(run.issue.id)
    .bind(run.project.id)
    .execute(&run.db.pool)
    .await
    .unwrap();
    assert_eq!(run.opening().await, Some(("sent".into(), None)));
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
            item(43, 10, 1, "sent"),
            item(42, 20, 2, "sent"),
            item(42, 10, 3, "other"),
            item(42, 10, 4, "sent")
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

fn credentials(id: i64, key: u8) -> Value {
    json!({"project_id":id,"signing_token":format!("whsec_{}",STANDARD.encode([key;32]))})
}

#[actix_web::test]
async fn disconnect_clears_mappings_only_when_it_removes_a_connection() {
    let db = TestDb::new().await;
    let owner = crate::common::seed_user(
        &db.pool,
        "owner@example.test",
        rustrak::models::UserRole::Admin,
    )
    .await;
    let token = crate::common::token_for(&db.pool, owner.id).await;
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    let me = "/api/gitlab/me";
    let url = "/api/gitlab";
    let fake = FakeGitLab::start().await;
    request!(app, token, put, url, setup(&fake), 200);
    request!(app, token, put, me, json!({"login":"dev"}), 200);
    request!(app, token, delete, url, json!({}), 204);
    assert_eq!(
        request!(app, token, get, me, json!({}), 200),
        json!({"login":null})
    );

    let mapping = request!(app, token, put, me, json!({"login":"next"}), 200);
    request!(app, token, delete, url, json!({}), 204);
    assert_eq!(request!(app, token, get, me, json!({}), 200), mapping);
}

#[actix_web::test]
async fn disconnect_retires_every_key_and_reconnect_keeps_old_links_inactive() {
    let run = AutoCreate::new().await;
    let token = token(&run.db).await;
    let app = crate::common::app_with_config(&run.db.pool, test_config()).await;
    let url = "/api/gitlab";
    run.change(json!({"projects":[credentials(43,2)]})).await;
    request!(
        app,
        token,
        post,
        &run.link_path(),
        json!({"reference":"12"}),
        201
    );
    request!(app, token, delete, url, json!({}), 204);

    let mut input = setup(&run.fake);
    for key in [1, 2] {
        input["projects"] = json!([credentials(42, key)]);
        let rejected = request!(app, token, put, url, &input, 400);
        assert!(
            rejected["error"]["message"]
                .as_str()
                .unwrap()
                .contains("fresh signing token")
        );
    }
    input["projects"] = json!([credentials(42, 3)]);
    request!(app, token, put, url, input, 200);
    request!(
        app,
        token,
        put,
        &format!("/api/projects/{}/gitlab", run.project.id),
        json!({"gitlab_project_id":42}),
        200
    );
    let status = request!(app, token, get, url, json!({}), 200);
    assert_eq!(status["projects"][0]["affected_links"], 0);
    assert_eq!(run.links().await, vec![12]);
}

#[cfg(feature = "postgres")]
#[actix_web::test]
async fn disconnect_waiting_on_a_deleted_row_leaves_its_replacement_alone() {
    let db = TestDb::new().await;
    let token = token(&db).await;
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    let insert = "INSERT INTO gitlab_connection
                  (id, generation, version, web_url, access_token, bot_id, username)
                  VALUES (1, $1, $1, 'https://example.test', 'fixture', 10, 'bot')";
    sqlx::query(insert)
        .bind("old")
        .execute(&db.pool)
        .await
        .unwrap();

    // FOR UPDATE sees the old row, waits for its deletion, then returns no row.
    // A subsequent unqualified DELETE would see the newly committed generation.
    let mut replacement = db.pool.begin().await.unwrap();
    let pid: i32 = sqlx::query_scalar("DELETE FROM gitlab_connection RETURNING pg_backend_pid()")
        .fetch_one(&mut *replacement)
        .await
        .unwrap();
    sqlx::query(insert)
        .bind("new")
        .execute(&mut *replacement)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO gitlab_projects(gitlab_project_id, generation, signing_token)
         VALUES (42, 'new', $1)",
    )
    .bind(credentials(42, 3)["signing_token"].as_str().unwrap())
    .execute(&mut *replacement)
    .await
    .unwrap();
    tokio::join!(
        async {
            request!(app, token, delete, "/api/gitlab", json!({}), 204);
        },
        async {
            crate::common::eventually(|| async {
                let waiting: bool = sqlx::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM pg_stat_activity
                                   WHERE $1 = ANY(pg_blocking_pids(pid)))",
                )
                .bind(pid)
                .fetch_one(&db.pool)
                .await
                .unwrap();
                waiting.then_some(())
            })
            .await;
            replacement.commit().await.unwrap();
        }
    );
    let status = request!(app, token, get, "/api/gitlab", json!({}), 200);
    assert_eq!(status["project_ids"], json!([42]));
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM gitlab_retired_keys")
            .fetch_one(&db.pool)
            .await
            .unwrap(),
        0
    );
}

fn api_change(second: u8, action: &str, changes: Value) -> Value {
    let mut value = issue_change(second, action, changes);
    value["project"]["id"] = json!(43);
    value["object_attributes"]["project_id"] = json!(43);
    value["object_attributes"]["id"] = json!(8112);
    value
}

#[actix_web::test]
async fn changes_validate_identity_scope_all_projects_and_use_conditional_updates() {
    let run = AutoCreate::new().await;
    let db = &run.db;
    let token = token(db).await;
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    let url = "/api/gitlab";
    let before = request!(app, token, get, url, json!({}), 200);
    let version = &before["version"];
    let binding = async || {
        sqlx::query_as::<_, (String, String, bool)>(
            "SELECT binding,code_mappings,auto_create_issues FROM gitlab_repositories",
        )
        .fetch_one(&db.pool)
        .await
        .unwrap()
    };
    let old = binding().await;
    let calls = run.fake.calls().len();
    let next = request!(
        app,
        token,
        patch,
        url,
        json!({"version":version,"projects":[credentials(43,2)]}),
        200
    );
    assert!(
        !run.fake.calls()[calls..]
            .iter()
            .any(|c| c.path.contains("/projects/42"))
    );
    assert_eq!(next["projects"][1]["full_name"], "team/sub/group/api");
    assert_eq!(next["project_ids"], json!([42, 43]));
    request!(
        app,
        token,
        patch,
        url,
        json!({"version":version,"remove_project_id":42}),
        409
    );
    let version = &next["version"];
    for body in [
        json!({"version":version,"web_url":"https://other.example.test"}),
        json!({"version":version,"access_token":"invalid token"}),
        json!({"version":version,"projects":[{"project_id":44,"signing_token":"  "}]}),
        json!({"version":version,"access_token":"changed"}),
        json!({"version":version,"access_token":"readonly"}),
        json!({"version":version,"projects":[credentials(43,1)]}),
        json!({"version":version,"projects":[{"project_id":43,"signing_token":"malformed"}]}),
        json!({"version":version,"projects":[credentials(42,3),credentials(42,4)]}),
        json!({"version":version,"remove_project_id":42,"access_token":"replacement"}),
    ] {
        request!(app, token, patch, url, body, 400);
    }
    request!(
        app,
        token,
        patch,
        url,
        json!({"version":version,"access_token":"limited"}),
        400
    );
    assert_eq!(request!(app, token, get, url, json!({}), 200), next);
    let calls = run.fake.calls().len();
    for blank in ["", "  \t"] {
        let unchanged = request!(
            app,
            token,
            patch,
            url,
            json!({"version":version,"access_token":blank,"projects":[{"project_id":42,"signing_token":blank}]}),
            200
        );
        assert_eq!(unchanged, next);
    }
    assert_eq!(run.fake.calls().len(), calls);
    let (wait, release) = run.fake.pause("GET", "/api/v4/projects/43");
    let ((), saved) = tokio::join!(
        async {
            request!(
                app,
                token,
                patch,
                url,
                json!({"version":version,"projects":[credentials(43,4)]}),
                409
            );
        },
        async {
            wait.await.unwrap();
            let saved = request!(
                app,
                token,
                patch,
                url,
                json!({"version":version,"access_token":"replacement","projects":[credentials(43,3)]}),
                200
            );
            release.send(()).unwrap();
            saved
        }
    );
    assert_ne!(saved["version"], next["version"]);
    assert_eq!(binding().await, old);
    for private in [
        "whsec_",
        "replacement",
        "fixture",
        "signing_token",
        "access_token",
    ] {
        assert!(!saved.to_string().contains(private));
    }
    assert!(
        sqlx::query_scalar::<_, bool>("SELECT access_token='replacement' FROM gitlab_connection")
            .fetch_one(&db.pool)
            .await
            .unwrap()
    );
    let now = Utc::now().timestamp();
    for (key, expected) in [(2, 401), (4, 401), (3, 204)] {
        let req = signed(
            "Issue Hook",
            api_change(1, "close", json!({})),
            "new-key",
            now,
            key,
        );
        assert_eq!(
            test::call_service(&app, req.to_request()).await.status(),
            expected
        );
    }
}

#[actix_web::test]
async fn a_rotated_key_invalidates_in_flight_hooks_but_keeps_replay_ids() {
    let run = AutoCreate::new().await;
    let db = &run.db;
    let token = token(db).await;
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    let url = "/api/gitlab";
    let links = format!(
        "/api/projects/{}/issues/{}/gitlab/links",
        run.project.id, run.issue.id
    );
    request!(app, token, post, &links, json!({"reference":"12"}), 201);
    let version = request!(app, token, get, url, json!({}), 200);
    let send = async |key, id: &str, action: &str| {
        let req = signed(
            "Issue Hook",
            issue_change(9, action, json!({})),
            id,
            Utc::now().timestamp(),
            key,
        );
        test::call_service(&app, req.to_request()).await.status()
    };
    assert_eq!(send(1, "seen", "update").await, 204);
    // Without the visibility flag, a comment waits for GitLab's answer.
    let note = json!({"object_kind":"note","project":{"id":42},"user":{"id":20,"username":"dev"},
        "issue":{"id":9012,"iid":12,"project_id":42},
        "object_attributes":{"id":5,"noteable_type":"Issue","noteable_id":9012,"author_id":20,
            "project_id":42,"action":"create","note":"late","system":false,"internal":false}});
    let pending = async {
        let req = signed("Note Hook", note, "pending", Utc::now().timestamp(), 1);
        test::call_service(&app, req.to_request()).await.status()
    };
    let (wait, release) = run.fake.pause("GET", "/api/v4/projects/42/issues/12");
    let (status, ()) = tokio::join!(pending, async {
        wait.await.unwrap();
        request!(
            app,
            token,
            patch,
            url,
            json!({"version":version["version"],"projects":[credentials(42,2)]}),
            200
        );
        release.send(()).unwrap();
    });
    assert_eq!(status, 401);
    let notes: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM gitlab_notes")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(notes, 0);
    assert_eq!(send(1, "old", "close").await, 401);
    assert_eq!(send(2, "seen", "close").await, 204);
    let resolved = async || {
        IssueService::get_by_id(&db.pool, run.issue.id)
            .await
            .unwrap()
            .is_resolved()
    };
    assert!(!resolved().await);
    assert_eq!(send(2, "fresh", "close").await, 204);
    assert!(resolved().await);
}

#[actix_web::test]
async fn a_settings_edit_during_either_repository_refresh_returns_conflict() {
    let run = AutoCreate::new().await;
    let token = token(&run.db).await;
    let app = crate::common::app_with_config(&run.db.pool, test_config()).await;
    let check = async |req: test::TestRequest, key: u8| {
        let (wait, release) = run.fake.pause("GET", "/api/v4/projects/42");
        let req = req
            .insert_header(crate::common::bearer(&token))
            .to_request();
        tokio::join!(
            async {
                let res = test::call_service(&app, req).await;
                assert_eq!(res.status(), 409);
                let body: Value = test::read_body_json(res).await;
                assert_eq!(body["error"]["type"], "Conflict");
            },
            async {
                wait.await.unwrap();
                run.change(json!({"projects":[credentials(43, key)]})).await;
                release.send(()).unwrap();
            }
        );
    };
    check(test::TestRequest::post().uri("/api/gitlab/test"), 2).await;

    // Only the picker needs a cache miss to trigger the refresh.
    sqlx::query("UPDATE gitlab_projects SET default_branch='' WHERE gitlab_project_id=42")
        .execute(&run.db.pool)
        .await
        .unwrap();
    let picker = format!("/api/gitlab/repositories?project_id={}", run.project.id);
    check(test::TestRequest::get().uri(&picker), 3).await;
}

#[actix_web::test]
async fn incremental_authorization_beyond_fifty_uses_the_cached_picker() {
    let run = AutoCreate::new().await;
    let token = token(&run.db).await;
    let app = crate::common::app_with_config(&run.db.pool, test_config()).await;
    let status = request!(app, token, get, "/api/gitlab", json!({}), 200);
    let batch: Vec<_> = (100..151).map(|i| credentials(i, i as u8)).collect();
    let status = request!(
        app,
        token,
        patch,
        "/api/gitlab",
        json!({"version":status["version"],"projects":batch}),
        200
    );
    assert_eq!(status["project_ids"].as_array().unwrap().len(), 52);
    let count = run.fake.calls().len();
    let rows = request!(
        app,
        token,
        get,
        &format!("/api/gitlab/repositories?project_id={}", run.project.id),
        json!({}),
        200
    );
    assert_eq!(rows.as_array().unwrap().len(), 52);
    assert_eq!(run.fake.calls().len(), count);
}

impl AutoCreate {
    fn link_path(&self) -> String {
        format!(
            "/api/projects/{}/issues/{}/gitlab/links",
            self.project.id, self.issue.id
        )
    }

    async fn change(&self, mut input: Value) -> Value {
        let token = token(&self.db).await;
        let app = crate::common::app_with_config(&self.db.pool, test_config()).await;
        let status = request!(app, token, get, "/api/gitlab", json!({}), 200);
        input["version"] = status["version"].clone();
        request!(app, token, patch, "/api/gitlab", input, 200)
    }
}

#[actix_web::test]
async fn issue_editors_can_use_the_primary_repository_without_settings_access() {
    use super::rbac_enforcement_test::user_with;
    use rustrak::models::rbac::{Action, Resource};

    let run = AutoCreate::new().await;
    let db = &run.db;
    let id = run.project.id;
    let editor = user_with(&db.pool, &[(Resource::Issues, Action::Update)], Some(id)).await;
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    let settings = format!("/api/projects/{id}/gitlab");
    let no_frame = issue(db, id, "").await;
    let path = format!("/api/projects/{id}/issues/{}/gitlab", no_frame.id);
    let create = format!("{path}/issues");
    let links = format!("{path}/links");
    run.change(json!({"projects":[credentials(43,2)]})).await;
    let calls = run.fake.calls().len();
    request!(app, editor, get, &settings, json!({}), 403);
    assert_eq!(
        request!(app, editor, get, &path, json!({}), 200),
        json!({"repository_bound":true,"links":[],"owners":[],"suspect_commits":[]})
    );
    request!(
        app,
        editor,
        post,
        &links,
        json!({"reference":"team/sub/group/api#12"}),
        403
    );
    assert_eq!(run.fake.calls().len(), calls);

    request!(app, editor, get, &format!("{path}/draft"), json!({}), 200);
    let created = request!(app, editor, post, &create, json!({}), 201);
    assert_eq!(created["number"], 7);
    request!(app, editor, post, &links, json!({"reference":"#12"}), 201);
    let details = request!(app, editor, get, &path, json!({}), 200);
    assert_eq!(details["repository_bound"], true);
    assert_eq!(details["links"].as_array().unwrap().len(), 2);
    // Linking can also be the first action on an issue.
    request!(
        app,
        editor,
        post,
        &run.link_path(),
        json!({"reference":"8"}),
        201
    );
}

#[actix_web::test]
async fn issue_binding_is_project_scoped_and_independent_of_link_history() {
    use super::rbac_enforcement_test::user_with;
    use rustrak::models::rbac::{Action, Resource};

    let run = AutoCreate::new().await;
    let pool = &run.db.pool;
    let id = run.project.id;
    let admin = token(&run.db).await;
    let reader = user_with(pool, &[(Resource::Issues, Action::Read)], Some(id)).await;
    let editor = user_with(pool, &[(Resource::Issues, Action::Update)], Some(id)).await;
    let no_issues = user_with(pool, &[(Resource::ProjectGitlab, Action::Read)], Some(id)).await;
    let app = crate::common::app_with_config(pool, test_config()).await;
    let path = format!("/api/projects/{id}/issues/{}/gitlab", run.issue.id);
    let create = format!("{path}/issues");
    let links = run.link_path();
    let link = json!({"reference":"12"});
    let other = ProjectService::create(
        pool,
        CreateProject {
            name: "Other".into(),
            slug: None,
            platform: None,
        },
    )
    .await
    .unwrap();
    let other_issue = issue(&run.db, other.id, "").await;
    let other_path = format!(
        "/api/projects/{}/issues/{}/gitlab",
        other.id, other_issue.id
    );
    request!(app, no_issues, get, &path, json!({}), 403);
    request!(app, editor, get, &other_path, json!({}), 404);
    request!(
        app,
        editor,
        get,
        &format!("/api/projects/{id}/issues/{}/gitlab", other_issue.id),
        json!({}),
        404
    );
    assert_eq!(
        request!(app, admin, get, &other_path, json!({}), 200)["repository_bound"],
        false
    );
    assert_eq!(
        request!(app, reader, get, &path, json!({}), 200)["repository_bound"],
        true
    );
    request!(app, reader, post, &create, json!({}), 403);
    request!(app, reader, post, &links, &link, 403);

    let saved = request!(app, editor, post, &links, &link, 201);
    let unlink = format!("{links}/{}", saved["id"]);
    request!(
        app,
        admin,
        delete,
        &format!("/api/projects/{id}/gitlab"),
        json!({}),
        204
    );
    let history = request!(app, reader, get, &path, json!({}), 200);
    assert_eq!(history["repository_bound"], false);
    assert_eq!(history["links"], json!([saved]));
    request!(app, reader, delete, &unlink, json!({}), 403);
    request!(app, editor, post, &create, json!({}), 404);
    request!(app, editor, post, &links, &link, 404);
    request!(app, editor, delete, &unlink, json!({}), 204);
    assert!(run.links().await.is_empty());
}

#[actix_web::test]
async fn cross_repository_references_enforce_local_permissions_before_using_the_bot() {
    use crate::common::{grant_project_role, seed_user, token_for};
    let run = AutoCreate::new().await;
    let db = &run.db;
    let admin = token(db).await;
    let user = seed_user(
        &db.pool,
        "member@example.test",
        rustrak::models::UserRole::Member,
    )
    .await;
    grant_project_role(&db.pool, run.project.id, user.id, "Project Admin")
        .await
        .unwrap();
    let member = token_for(&db.pool, user.id).await;
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    let status = run.change(json!({"projects":[credentials(43,2)]})).await;
    let path = run.link_path();
    let count = run.fake.calls().len();
    request!(
        app,
        member,
        patch,
        "/api/gitlab",
        json!({"version":status["version"],"remove_project_id":42}),
        403
    );
    let link = json!({"reference":"team/sub/group/api#12"});
    request!(app, member, post, &path, &link, 403);
    for reference in [
        "https://other.example.test/team/sub/group/api/-/issues/12",
        "other/project#12",
        "team/../group/api#12",
        "team//group/api#12",
        "team/sub/group/api#12?x",
        "team/sub/group/api#0",
        "team/sub/group/api#-1",
        &format!("{}/team/sub/group/api/-/merge_requests/12", run.fake.url),
        &format!("{}/team/sub/group/api/-/issues/12#note_2", run.fake.url),
    ] {
        request!(app, admin, post, &path, json!({"reference":reference}), 400);
    }
    assert_eq!(run.fake.calls().len(), count);
    let other = ProjectService::create(
        &db.pool,
        CreateProject {
            name: "API".into(),
            slug: Some("api".into()),
            platform: None,
        },
    )
    .await
    .unwrap();
    request!(
        app,
        admin,
        put,
        &format!("/api/projects/{}/gitlab", other.id),
        json!({"gitlab_project_id":43}),
        200
    );
    let count = run.fake.calls().len();
    request!(app, member, post, &path, &link, 403);
    grant_project_role(&db.pool, other.id, user.id, "Viewer")
        .await
        .unwrap();
    request!(app, member, post, &path, &link, 403);
    assert_eq!(run.fake.calls().len(), count);
    grant_project_role(&db.pool, other.id, user.id, "Editor")
        .await
        .unwrap();
    for iid in [13, 14, 15] {
        request!(
            app,
            member,
            post,
            &path,
            json!({"reference":format!("team/sub/group/api#{iid}")}),
            400
        );
    }
    assert!(run.links().await.is_empty());
    let saved = request!(app, member, post, &path, &link, 201);
    request!(
        app,
        member,
        delete,
        &format!("{path}/{}", saved["id"]),
        json!({}),
        204
    );
    assert!(run.links().await.is_empty());
    assert!(!run.fake.calls().iter().any(|c| c.method == "DELETE"));
}

#[actix_web::test]
async fn same_iid_in_an_unbound_target_routes_both_ways_without_echo() {
    use super::github_test::{self as hub, FakeGitHub};
    use rustrak::services::repository::{mirror_assignee, mirror_comment, mirror_status};
    let run = AutoCreate::new().await;
    let db = &run.db;
    let token = token(db).await;
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    let path = run.link_path();
    run.change(json!({"projects":[credentials(43,2)]})).await;
    let full = format!("{}/team/sub/group/api/-/issues/12", run.fake.url);
    let cross = request!(app, token, post, &path, json!({"reference":full}), 201);
    assert_eq!(cross["url"], full);
    request!(
        app,
        token,
        post,
        &path,
        json!({"reference":"team/sub/group/api#12"}),
        409
    );
    run.run().await.unwrap();
    assert!(run.posts().is_empty());
    let primary = request!(app, token, post, &path, json!({"reference":"#12"}), 201);
    assert_ne!(cross["id"], primary["id"]);
    let writes = |method: &str| {
        run.fake
            .calls()
            .into_iter()
            .filter(|c| c.method == method)
            .collect::<Vec<_>>()
    };
    let notes = writes("POST");
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[0].path, "/api/v4/projects/43/issues/12/notes");
    assert!(
        notes[0].body["body"]
            .as_str()
            .unwrap()
            .contains(&run.issue.id.to_string())
    );
    rustrak::services::IssueSocialService::add_comment(&db.pool, run.issue.id, None, "Hello")
        .await
        .unwrap();
    mirror_comment(db.pool.clone(), run.issue.id, None, None, "Hello".into())
        .await
        .unwrap();
    let notes = writes("POST");
    assert_eq!(notes.len(), 4);
    assert_eq!(notes[2].path, notes[0].path);
    assert_eq!(notes[3].path, notes[1].path);
    let github = FakeGitHub::start().await;
    hub::connect(db, &github, run.project.id).await;
    hub::link_12(db, run.issue.id).await;
    let user = crate::common::seed_user(
        &db.pool,
        "owner@example.test",
        rustrak::models::UserRole::Admin,
    )
    .await;
    sqlx::query("UPDATE users SET gitlab_login='dev' WHERE id=$1")
        .bind(user.id)
        .execute(&db.pool)
        .await
        .unwrap();
    let delivery = async |s, action: &str, changes: Value| {
        let req = signed(
            "Issue Hook",
            api_change(s, action, changes),
            &format!("cross-{s}"),
            Utc::now().timestamp(),
            2,
        );
        let start = writes("PUT").len();
        assert_eq!(
            test::call_service(&app, req.to_request()).await.status(),
            204
        );
        crate::common::eventually(|| async {
            // Each destination completes independently. The first PUT can
            // precede the GitHub request even on an otherwise idle runtime.
            let drained: bool =
                sqlx::query_scalar("SELECT NOT EXISTS(SELECT 1 FROM repository_outbox)")
                    .fetch_one(&db.pool)
                    .await
                    .unwrap();
            (writes("PUT").len() > start && drained).then_some(())
        })
        .await;
        let calls = writes("PUT");
        assert_eq!(calls.len(), start + 1);
        assert_eq!(calls[start].path, "/api/v4/projects/42/issues/12");
        calls[start].body.clone()
    };
    assert_eq!(
        delivery(2, "close", json!({})).await["state_event"],
        "close"
    );
    assert_eq!(github.issue_writes().len(), 1);
    assert_eq!(
        delivery(3, "reopen", json!({})).await["state_event"],
        "reopen"
    );
    assert_eq!(github.issue_writes().len(), 2);
    assert_eq!(
        delivery(
            4,
            "update",
            json!({"assignees":{"current":[{"username":"dev"}]}})
        )
        .await["assignee_ids"],
        json!([20])
    );
    IssueService::assign(&db.pool, run.issue.id, None, None)
        .await
        .unwrap();
    mirror_assignee(db.pool.clone(), run.issue.id)
        .await
        .unwrap();
    let calls = writes("PUT");
    assert_eq!(calls.len(), 5);
    assert_eq!(calls[3].path, "/api/v4/projects/43/issues/12");
    assert_eq!(calls[3].body["assignee_ids"], json!([]));
    IssueService::resolve(&db.pool, run.issue.id).await.unwrap();
    mirror_status(db.pool.clone(), run.issue.id).await.unwrap();
    assert_eq!(writes("PUT").len(), 7);
    let note = json!({"object_kind":"note","project":{"id":43},"user":{"id":20},"issue":{"id":8112,"iid":12,"project_id":43,"confidential":false},"object_attributes":{"id":19,"noteable_type":"Issue","noteable_id":8112,"author_id":20,"project_id":43,"action":"create","note":"visible","system":false,"internal":false}});
    let req = signed("Note Hook", note, "cross-note", Utc::now().timestamp(), 2);
    assert_eq!(
        test::call_service(&app, req.to_request()).await.status(),
        204
    );
    let id: i32 = sqlx::query_scalar("SELECT link_id FROM gitlab_notes")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    assert_eq!(cross["id"], id);
    assert_eq!(writes("POST").len(), 4);
}

#[actix_web::test]
async fn removal_reauthorization_and_rebinding_do_not_resurrect_historical_links() {
    use rustrak::services::repository::mirror_comment;
    let run = AutoCreate::new().await;
    let db = &run.db;
    let token = token(db).await;
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    let path = run.link_path();
    run.change(json!({"projects":[credentials(43,2)]})).await;
    let link = json!({"reference":"team/sub/group/api#12"});
    request!(app, token, post, &path, &link, 201);
    run.run().await.unwrap();
    assert!(run.posts().is_empty());
    let version = request!(app, token, get, "/api/gitlab", json!({}), 200);
    assert_eq!(version["projects"][1]["affected_links"], 1);
    assert_eq!(version["projects"][1]["primary_bindings"], 0);
    run.change(json!({"remove_project_id":43})).await;
    let now = Utc::now().timestamp();
    let req = signed(
        "Issue Hook",
        api_change(2, "close", json!({})),
        "removed",
        now,
        2,
    );
    assert_eq!(
        test::call_service(&app, req.to_request()).await.status(),
        401
    );
    request!(app, token, post, &path, &link, 400);
    run.run().await.unwrap();
    assert_eq!(run.posts().len(), 1);
    let opening = run.opening().await;
    let stats = run.change(json!({"projects":[credentials(43,3)]})).await;
    assert_eq!(stats["projects"][1]["affected_links"], 0);
    assert_eq!(run.opening().await, opening);
    let req = signed(
        "Issue Hook",
        api_change(3, "close", json!({})),
        "readded",
        now,
        3,
    );
    assert_eq!(
        test::call_service(&app, req.to_request()).await.status(),
        204
    );
    assert!(
        !IssueService::get_by_id(&db.pool, run.issue.id)
            .await
            .unwrap()
            .is_resolved()
    );
    let comment = async || {
        rustrak::services::IssueSocialService::add_comment(&db.pool, run.issue.id, None, "local")
            .await
            .unwrap();
        mirror_comment(db.pool.clone(), run.issue.id, None, None, "local".into())
            .await
            .unwrap()
    };
    let before = run.fake.calls().len();
    comment().await;
    let calls = run.fake.calls();
    assert_eq!(calls.len(), before + 1);
    assert_eq!(calls[before].path, "/api/v4/projects/42/issues/7/notes");
    request!(app, token, post, &path, &link, 201);
    assert_eq!(run.links().await.len(), 3);
    run.change(json!({"remove_project_id":42})).await;
    let after = run.change(json!({"projects":[credentials(42,4)]})).await;
    assert_eq!(after["projects"][0]["primary_bindings"], 0);
    request!(
        app,
        token,
        put,
        &format!("/api/projects/{}/gitlab", run.project.id),
        json!({"gitlab_project_id":42}),
        200
    );
    let before = run.fake.calls().len();
    comment().await;
    assert_eq!(run.fake.calls().len(), before);
    assert_eq!(run.links().await.len(), 3);
}

#[actix_web::test]
async fn removing_and_adding_a_target_during_lookup_cannot_complete_the_old_link() {
    let run = AutoCreate::new().await;
    let token = token(&run.db).await;
    let app = crate::common::app_with_config(&run.db.pool, test_config()).await;
    run.change(json!({"projects":[credentials(43,2)]})).await;
    let (wait, release) = run.fake.pause("GET", "/api/v4/projects/43/issues/12");
    let path = run.link_path();
    tokio::join!(
        async {
            request!(
                app,
                token,
                post,
                &path,
                json!({"reference":"team/sub/group/api#12"}),
                409
            );
        },
        async {
            wait.await.unwrap();
            run.change(json!({"remove_project_id":43})).await;
            run.change(json!({"projects":[credentials(43,3)]})).await;
            release.send(()).unwrap();
        }
    );
    assert!(run.links().await.is_empty());
    assert!(!run.fake.calls().iter().any(|c| c.method == "POST"));
}

#[actix_web::test]
async fn editing_credentials_and_another_project_preserves_the_entire_primary_binding() {
    let run = AutoCreate::new().await;
    let pool = &run.db.pool;
    let owner = crate::common::seed_user(
        pool,
        "maintainer@example.test",
        rustrak::models::UserRole::Admin,
    )
    .await;
    sqlx::query("UPDATE users SET gitlab_login='dev' WHERE id=$1")
        .bind(owner.id)
        .execute(pool)
        .await
        .unwrap();
    run.run().await.unwrap();
    let marker = run.opening().await;
    assert!(marker.is_some());
    let binding: String = sqlx::query_scalar("SELECT binding FROM gitlab_repositories")
        .fetch_one(pool)
        .await
        .unwrap();
    sqlx::query("UPDATE gitlab_repositories SET code_mappings=$1, issue_template=$2, codeowners='*.rs @dev'")
        .bind(json!([{"stack_root":"src","source_root":"lib"}]).to_string())
        .bind(json!({"title_prefix":"[Code]"}).to_string()).execute(pool).await.unwrap();
    sqlx::query("UPDATE gitlab_connection SET issue_template=$1")
        .bind(json!({"title_prefix":"[Global]"}).to_string())
        .execute(pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO gitlab_commits(binding,repo_full_name,sha,message,author_name,url,files,committed_at)
        SELECT binding,repo_full_name,'abc','Update','dev','url','[]',$1 FROM gitlab_repositories")
        .bind(Utc::now()).execute(pool).await.unwrap();
    let snapshot = async || {
        sqlx::query_as::<_, (String, String, String, String, String, String, i32, i64)>(
            "SELECT r.code_mappings,r.issue_template,r.codeowners,c.issue_template,
             u.gitlab_login,g.sha,l.id,l.number FROM gitlab_repositories r
             JOIN gitlab_commits g ON g.binding=r.binding
             JOIN gitlab_links l ON l.binding=r.binding
             JOIN gitlab_connection c ON c.id=1
             JOIN users u ON u.id=$1 WHERE r.binding=$2 AND r.auto_create_issues",
        )
        .bind(owner.id)
        .bind(&binding)
        .fetch_one(pool)
        .await
        .unwrap()
    };
    let before = snapshot().await;
    let added = run.change(json!({"projects":[credentials(43,2)]})).await;
    let token = token(&run.db).await;
    let app = crate::common::app_with_config(pool, test_config()).await;
    // The second key conflicts with a key retired by the first change.
    // The account token, version and both key updates must roll back together.
    request!(
        app,
        token,
        patch,
        "/api/gitlab",
        json!({"version":added["version"],"access_token":"replacement","projects":[credentials(42,3),credentials(43,1)]}),
        400
    );
    assert_eq!(
        request!(app, token, get, "/api/gitlab", json!({}), 200),
        added
    );
    assert!(
        sqlx::query_scalar::<_, bool>("SELECT access_token='fixture' FROM gitlab_connection")
            .fetch_one(pool)
            .await
            .unwrap()
    );
    run.change(json!({"projects":[credentials(42,3)],"access_token":"replacement"}))
        .await;
    let status = run.change(json!({"remove_project_id":43})).await;
    request!(
        app,
        token,
        patch,
        "/api/gitlab",
        json!({"version":status["version"],"projects":[credentials(43,2)]}),
        400
    );
    assert_eq!(snapshot().await, before);
    assert_eq!(run.opening().await, marker);
    run.run().await.unwrap();
    assert_eq!(run.posts().len(), 1);
}

#[actix_web::test]
async fn core_plugin_writes_need_the_separate_gitlab_grant() {
    use super::github_test::{self as hub, FakeGitHub, HelloPlugin, alive_tasks};
    use rustrak::models::rbac::{Action, Resource};
    use rustrak::plugins::{
        core_api::{Caller, CoreCall, source},
        events::PluginEvents,
    };

    let run = AutoCreate::new().await;
    let db = &run.db;
    let project = run.project.id;
    let id = run.issue.id;
    let github = FakeGitHub::start().await;
    hub::connect(db, &github, project).await;
    hub::link_12(db, id).await;
    let token = token(db).await;
    let app = crate::common::app_with_config(&db.pool, test_config()).await;
    run.change(json!({"projects":[credentials(43,2)]})).await;
    for reference in ["8", "team/sub/group/api#12"] {
        request!(
            app,
            token,
            post,
            &run.link_path(),
            json!({"reference":reference}),
            201
        );
    }
    let _hello = HelloPlugin::install(db, project).await;
    let user = crate::common::seed_user(
        &db.pool,
        "dev@example.test",
        rustrak::models::UserRole::Admin,
    )
    .await;
    sqlx::query("UPDATE users SET gitlab_login='dev', github_login='hub-dev' WHERE id=$1")
        .bind(user.id)
        .execute(&db.pool)
        .await
        .unwrap();
    for gitlab in [false, true] {
        let call = source(Caller {
            pool: db.pool.clone(),
            plugin: "hello".into(),
            grants: vec![(Resource::Issues, Action::Update)],
            gitlab,
            person: None,
            events: PluginEvents::new(None),
            settings: Default::default(),
            direct: vec![],
            smtp: test_config().smtp,
            dashboard_url: "https://rustrak.example.test".into(),
        });
        use rustrak::services::issue_social::{ACTING_PLUGIN, ActingPlugin};
        IssueService::unresolve(&db.pool, id).await.unwrap();
        // Sent before counting: this one is not the plugin's.
        rustrak::services::repository::mirror_status(db.pool.clone(), id)
            .await
            .unwrap();
        let before = run.fake.calls().len();
        let tasks = alive_tasks();
        let text = if gitlab { "shared" } else { "local" };
        let writes = github.issue_writes().len();
        tokio::task::spawn_blocking(move || {
            for op in [
                CoreCall::CommentIssue(id.to_string(), text.into()),
                CoreCall::AssignIssue(id.to_string(), Some("dev@example.test".into())),
            ] {
                call(op, std::time::Duration::from_secs(15)).unwrap();
            }
        })
        .await
        .unwrap();
        ACTING_PLUGIN
            .scope(
                ActingPlugin {
                    name: "hello".into(),
                    gitlab,
                },
                IssueService::change_status(
                    &db.pool,
                    id,
                    rustrak::models::StatusChange::Set("resolved", None),
                    None,
                ),
            )
            .await
            .unwrap();
        crate::common::eventually(|| async {
            let delivered = !gitlab
                || run.fake.calls()[before..]
                    .iter()
                    .filter(|call| matches!(call.method.as_str(), "POST" | "PUT"))
                    .count()
                    >= 3;
            (delivered && github.issue_writes().len() >= writes + 2 && alive_tasks() <= tasks)
                .then_some(())
        })
        .await;
        let issue = IssueService::get_by_id(&db.pool, id).await.unwrap();
        assert_eq!(issue.assigned_to, Some(user.id));
        assert!(issue.is_resolved());
        let activity = rustrak::services::IssueSocialService::list_activity(&db.pool, id)
            .await
            .unwrap();
        assert!(
            activity
                .iter()
                .any(|entry| entry.data.contains(text)
                    && entry.plugin_id.as_deref() == Some("hello"))
        );
        let calls = run.fake.calls();
        let sent = &calls[before..];
        if gitlab {
            assert!(
                sent.iter()
                    .any(|c| c.method == "PUT" && c.body["state_event"] == "close")
            );
            assert!(
                sent.iter()
                    .any(|c| c.method == "POST" && c.body["body"].as_str().unwrap().contains(text))
            );
            assert!(
                sent.iter()
                    .any(|c| c.method == "PUT" && c.body["assignee_ids"] == json!([20]))
            );
            assert!(!sent.iter().any(|c| c.path.contains("/projects/43/")));
        } else {
            assert!(sent.is_empty(), "{sent:?}");
        }
    }
}

#[actix_web::test]
async fn cross_link_waits_for_an_uncommitted_owner_before_approval() {
    use crate::common::{grant_project_role, seed_user, token_for};
    let run = AutoCreate::new().await;
    let pool = &run.db.pool;
    let app = crate::common::app_with_config(pool, test_config()).await;
    run.change(json!({"projects":[credentials(43,2)]})).await;
    let admin = token(&run.db).await;
    let member = seed_user(
        pool,
        "member@example.test",
        rustrak::models::UserRole::Member,
    )
    .await;
    let editor = token_for(pool, member.id).await;
    grant_project_role(pool, run.project.id, member.id, "Project Admin")
        .await
        .unwrap();
    let create = async |name: &str| {
        ProjectService::create(
            pool,
            CreateProject {
                name: name.into(),
                slug: None,
                platform: None,
            },
        )
        .await
        .unwrap()
        .id
    };
    let approved = create("Approved").await;
    let denied = create("Denied").await;
    grant_project_role(pool, approved, member.id, "Editor")
        .await
        .unwrap();
    request!(
        app,
        admin,
        put,
        &format!("/api/projects/{approved}/gitlab"),
        json!({"gitlab_project_id":43}),
        200
    );
    let (wait, release) = run.fake.pause("GET", "/api/v4/projects/43/issues/12");
    tokio::join!(
        async {
            request!(
                app,
                editor,
                post,
                &run.link_path(),
                json!({"reference":"team/sub/group/api#12"}),
                403
            );
        },
        async {
            wait.await.unwrap();
            let mut tx = rustrak::db::begin_write(pool).await.unwrap();
            sqlx::query("INSERT INTO gitlab_repositories(project_id,gitlab_project_id,binding,bound_at,
                repo_full_name,default_branch,code_mappings,auto_create_issues,auto_create_conditions,issue_template)
                SELECT $1,gitlab_project_id,'other-owner',bound_at,repo_full_name,default_branch,
                code_mappings,auto_create_issues,auto_create_conditions,issue_template
                FROM gitlab_repositories WHERE project_id=$2")
                .bind(denied).bind(approved).execute(&mut *tx).await.unwrap();
            release.send(()).unwrap();
            #[cfg(feature = "postgres")]
            {
                let pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
                    .fetch_one(&mut *tx)
                    .await
                    .unwrap();
                crate::common::eventually(|| async {
                    sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE $1=ANY(pg_blocking_pids(pid)))")
                        .bind(pid).fetch_one(pool).await.unwrap().then_some(())
                }).await;
            }
            tx.commit().await.unwrap();
        }
    );
    assert!(run.links().await.is_empty());
    assert!(!run.fake.calls().iter().any(|c| c.method == "POST"));
}

#[actix_web::test]
async fn rejected_backlinks_recover_without_relinking_or_duplicating_notes() {
    use rustrak::services::repository::outbox::retry_pending;
    let run = AutoCreate::new().await;
    let pool = &run.db.pool;
    let admin = token(&run.db).await;
    let app = crate::common::app_with_config(pool, test_config()).await;
    const PATH: &str = "/api/v4/projects/42/issues/8/notes";
    let send = async || {
        run.fake.reply("POST", PATH, 503, json!({}));
        request!(
            app,
            admin,
            post,
            &run.link_path(),
            json!({"reference":"8"}),
            201
        )
    };
    let retry = async || {
        sqlx::query("UPDATE repository_outbox SET next_attempt=0")
            .execute(pool)
            .await
            .unwrap();
        retry_pending(pool).await.unwrap();
    };
    let posts = || {
        run.fake
            .calls()
            .into_iter()
            .filter(|c| c.path == PATH && c.method == "POST")
            .collect::<Vec<_>>()
    };
    let link = send().await;
    assert_eq!(run.links().await, [8]);
    run.fake.reply("GET", PATH, 200, json!([]));
    tokio::join!(retry(), retry());
    retry().await;
    assert_eq!(posts().len(), 2);
    assert_eq!(posts()[0].body, posts()[1].body);
    let unlink = async |id: &Value| {
        request!(
            app,
            admin,
            delete,
            &format!("{}/{}", run.link_path(), id),
            json!({}),
            204
        );
    };
    unlink(&link["id"]).await;
    let link = send().await;
    // A lost response after a successful POST must not duplicate the note.
    run.fake.reply(
        "GET",
        PATH,
        200,
        json!([{"author":{"id":10},"body":posts()[2].body["body"]}]),
    );
    retry().await;
    assert_eq!(posts().len(), 3);
    unlink(&link["id"]).await;
    let link = send().await;
    unlink(&link["id"]).await;
    let before = run.fake.calls().len();
    retry().await;
    assert_eq!(run.fake.calls().len(), before);
    send().await;
    request!(app, admin, delete, "/api/gitlab", json!({}), 204);
    let before = run.fake.calls().len();
    retry().await;
    assert_eq!(run.fake.calls().len(), before);
}

#[actix_web::test]
async fn redelivery_retries_only_unfinished_targets_and_respects_revocation() {
    use super::github_test::{self as hub, FakeGitHub};
    let run = AutoCreate::new().await;
    let pool = &run.db.pool;
    let github = FakeGitHub::start().await;
    hub::connect(&run.db, &github, run.project.id).await;
    hub::link_12(&run.db, run.issue.id).await;
    let user =
        crate::common::seed_user(pool, "dev@example.test", rustrak::models::UserRole::Admin).await;
    sqlx::query("UPDATE users SET gitlab_login='dev',github_login='hub-dev' WHERE id=$1")
        .bind(user.id)
        .execute(pool)
        .await
        .unwrap();
    let admin = token(&run.db).await;
    let app = crate::common::app_with_config(pool, test_config()).await;
    run.change(json!({"projects":[credentials(43,2)]})).await;
    for reference in ["7", "8", "team/sub/group/api#12"] {
        request!(
            app,
            admin,
            post,
            &run.link_path(),
            json!({"reference":reference}),
            201
        );
    }
    const FAILED: &str = "/api/v4/projects/43/issues/12";
    let send = async |message: &str, assign: bool| {
        let mut body = json!({"object_kind":"issue","project":{"id":42},"user":{"id":20},
            "object_attributes":{"id":9001,"iid":7,"project_id":42,"action":"close","state":"closed","confidential":false}});
        if assign {
            body["changes"] = json!({"assignees":{"current":[{"username":"dev"}]}});
        } else {
            body["object_attributes"]["action"] = json!("reopen");
            body["object_attributes"]["state"] = json!("opened");
        }
        let res = test::call_service(&app, hook("Issue Hook", body, message).to_request()).await;
        assert!(res.status().is_success());
    };
    let pending = async |failed: i64| {
        crate::common::eventually(|| async {
            let counts: (i64, i64) = sqlx::query_as(
                "SELECT COUNT(*),COUNT(*) FILTER (WHERE next_attempt>0) FROM repository_outbox",
            )
            .fetch_one(pool)
            .await
            .unwrap();
            (counts == (failed, failed)).then_some(())
        })
        .await;
    };
    let writes = || {
        run.fake
            .calls()
            .into_iter()
            .filter(|c| c.method == "PUT")
            .collect::<Vec<_>>()
    };
    for _ in 0..2 {
        run.fake.reply("PUT", FAILED, 503, json!({}));
    }
    send("partial", true).await;
    pending(2).await;
    assert_eq!(github.issue_writes().len(), 2);
    assert_eq!(writes().len(), 4);
    send("partial", true).await;
    pending(0).await;
    send("partial", true).await;
    assert_eq!(github.issue_writes().len(), 2);
    assert_eq!(writes().len(), 6);
    assert!(writes()[4..].iter().all(|call| call.path == FAILED));
    assert!(!writes().iter().any(|call| call.path.ends_with("/issues/7")));
    run.fake.reply("PUT", FAILED, 503, json!({}));
    send("newer", false).await;
    pending(1).await;
    run.change(json!({"remove_project_id":43})).await;
    run.change(json!({"projects":[credentials(43,3)]})).await;
    let before = writes().len();
    send("newer", false).await;
    pending(0).await;
    assert_eq!(writes().len(), before);
}

/// GitLab turns a webhook off after four failed deliveries in a row, and
/// anyone can comment on a public project.
#[actix_web::test]
async fn people_outside_the_project_neither_break_the_webhook_nor_get_lost() {
    let run = AutoCreate::new().await;
    let pool = &run.db.pool;
    let admin = token(&run.db).await;
    let app = crate::common::app_with_config(pool, test_config()).await;
    request!(
        app,
        admin,
        post,
        &run.link_path(),
        json!({"reference":"7"}),
        201
    );
    let send = async |event: &str, body: Value, id: &str| {
        let res = test::call_service(&app, hook(event, body, id).to_request()).await;
        assert_eq!(res.status(), 204, "{id}");
    };
    let resolved = async || {
        IssueService::get_by_id(pool, run.issue.id)
            .await
            .unwrap()
            .is_resolved()
    };
    let note = |iid: i64| {
        json!({"object_kind":"note","project":{"id":42},"user":{"id":999,"username":"visitor"},
            "issue":{"id":9000 + iid,"iid":iid,"project_id":42,"confidential":false},
            "object_attributes":{"id":iid,"noteable_type":"Issue","noteable_id":9000 + iid,"author_id":999,
                "project_id":42,"action":"create","note":"Me too","system":false,"internal":false}})
    };
    send("Note Hook", note(99), "unlinked").await;
    send("Note Hook", note(7), "linked").await;
    send(
        "Merge Request Hook",
        json!({"object_kind":"merge_request","project":{"id":42},"user":{"id":999}}),
        "unused",
    )
    .await;
    let notes: Vec<String> =
        sqlx::query_scalar("SELECT data FROM issue_activity WHERE type='note'")
            .fetch_all(pool)
            .await
            .unwrap();
    assert_eq!(notes.len(), 1);
    assert!(notes[0].contains("visitor"));

    let mut close = json!({"object_kind":"issue","project":{"id":42},"user":{"id":999,"username":"visitor"},
        "object_attributes":{"id":9001,"iid":7,"project_id":42,"action":"close","state":"closed","confidential":false}});
    send("Issue Hook", close.clone(), "close").await;
    assert!(resolved().await);
    close["object_attributes"]["action"] = json!("reopen");
    close["object_attributes"]["state"] = json!("opened");
    send("Issue Hook", close, "reopen").await;
    assert!(!resolved().await);
    // An instance administrator pushes without being a member.
    let push = json!({"object_kind":"push","project":{"id":42},"project_id":42,"user_id":1,
        "ref":"refs/heads/trunk","total_commits_count":1,
        "commits":[{"id":"c".repeat(40),"message":"Fixes WEB-1","timestamp":Utc::now().to_rfc3339()}]});
    send("Push Hook", push, "push").await;
    assert!(resolved().await);
}

#[actix_web::test]
async fn a_relay_to_a_deleted_issue_is_given_up() {
    let run = AutoCreate::new().await;
    let pool = &run.db.pool;
    let admin = token(&run.db).await;
    let app = crate::common::app_with_config(pool, test_config()).await;
    for reference in ["7", "8"] {
        request!(
            app,
            admin,
            post,
            &run.link_path(),
            json!({"reference":reference}),
            201
        );
    }
    const GONE: &str = "/api/v4/projects/42/issues/8";
    for _ in 0..40 {
        run.fake.reply("PUT", GONE, 404, json!({}));
    }
    let close = json!({"object_kind":"issue","project":{"id":42},"user":{"id":20},
        "object_attributes":{"id":9001,"iid":7,"project_id":42,"action":"close","state":"closed","confidential":false}});
    test::call_service(&app, hook("Issue Hook", close, "gone").to_request()).await;
    let queued = async || {
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM repository_outbox")
            .fetch_one(pool)
            .await
            .unwrap()
    };
    run.fake.wait_for("PUT", GONE).await;
    for attempt in 0..25 {
        if attempt == 5 {
            assert_eq!(queued().await, 1);
        }
        sqlx::query("UPDATE repository_outbox SET next_attempt=0")
            .execute(pool)
            .await
            .unwrap();
        rustrak::services::repository::outbox::retry_pending(pool)
            .await
            .unwrap();
    }
    assert_eq!(queued().await, 0);
    let tried = run
        .fake
        .calls()
        .iter()
        .filter(|c| c.method == "PUT")
        .count();
    assert_eq!(tried, 20);
}

/// The fake GitHub answers the first write to this issue late.
#[actix_web::test]
async fn an_edit_made_while_github_is_closing_wins() {
    use super::github_test::{self as hub, FakeGitHub};
    let run = AutoCreate::new().await;
    let pool = &run.db.pool;
    let github = FakeGitHub::start().await;
    hub::connect(&run.db, &github, run.project.id).await;
    hub::link_slow(&run.db, run.issue.id).await;
    let admin = token(&run.db).await;
    let app = crate::common::app_with_config(pool, test_config()).await;
    request!(
        app,
        admin,
        post,
        &run.link_path(),
        json!({"reference":"7"}),
        201
    );
    let close = json!({"object_kind":"issue","project":{"id":42},"user":{"id":20},
        "object_attributes":{"id":9001,"iid":7,"project_id":42,"action":"close","state":"closed","confidential":false}});
    test::call_service(&app, hook("Issue Hook", close, "close").to_request()).await;
    crate::common::eventually(|| async { (!github.issue_writes().is_empty()).then_some(()) }).await;
    IssueService::change_status(
        pool,
        run.issue.id,
        rustrak::models::StatusChange::Set("unresolved", None),
        None,
    )
    .await
    .unwrap();
    crate::common::eventually(|| async {
        (github.issue_writes().last() == Some(&json!({"state":"open"}))).then_some(())
    })
    .await;
}

/// The first write holds the issue's lock while a person, then a plugin
/// without the GitLab grant, change both fields behind it.
#[actix_web::test]
async fn a_persons_write_never_publishes_a_denied_plugins_edit() {
    use rustrak::models::StatusChange;
    use rustrak::services::issue_social::{ACTING_PLUGIN, ActingPlugin};
    let run = AutoCreate::new().await;
    let pool = &run.db.pool;
    let admin = token(&run.db).await;
    let app = crate::common::app_with_config(pool, test_config()).await;
    let user =
        crate::common::seed_user(pool, "dev@example.test", rustrak::models::UserRole::Admin).await;
    sqlx::query("UPDATE users SET gitlab_login='dev' WHERE id=$1")
        .bind(user.id)
        .execute(pool)
        .await
        .unwrap();
    request!(
        app,
        admin,
        post,
        &run.link_path(),
        json!({"reference":"7"}),
        201
    );
    let id = run.issue.id;
    let set = |status| IssueService::change_status(pool, id, StatusChange::Set(status, None), None);
    let assign = async |user| {
        IssueService::assign(pool, id, user, None).await.unwrap();
        rustrak::services::repository::spawn(
            "assignee sync",
            rustrak::services::repository::mirror_assignee(pool.clone(), id),
        );
    };
    let (wait, release) = run.fake.pause("PUT", "/api/v4/projects/42/issues/7");
    set("resolved").await.unwrap();
    wait.await.unwrap();
    set("unresolved").await.unwrap();
    assign(Some(user.id)).await;
    let plugin = ActingPlugin {
        name: "hello".into(),
        gitlab: false,
    };
    ACTING_PLUGIN
        .scope(plugin, async {
            set("resolved").await.unwrap();
            assign(None).await;
        })
        .await;
    release.send(()).unwrap();
    let writes = || {
        run.fake
            .calls()
            .into_iter()
            .filter(|c| c.method == "PUT")
            .map(|c| c.body)
            .collect::<Vec<_>>()
    };
    crate::common::eventually(|| async { (writes().len() >= 3).then_some(()) }).await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let (states, people): (Vec<_>, Vec<_>) = writes()
        .into_iter()
        .partition(|body| body["state_event"].is_string());
    assert_eq!(
        states,
        [
            json!({"state_event":"close"}),
            json!({"state_event":"reopen"})
        ]
    );
    assert_eq!(people, [json!({"assignee_ids":[20]})]);
}

/// Resolving, assigning and commenting while GitLab is down. It did store the
/// first comment, and only its answer was lost.
#[actix_web::test]
async fn local_edits_reach_gitlab_after_an_outage() {
    const ISSUE: &str = "/api/v4/projects/42/issues/7";
    const NOTES: &str = "/api/v4/projects/42/issues/7/notes";
    let run = AutoCreate::new().await;
    let pool = &run.db.pool;
    let admin = token(&run.db).await;
    let app = crate::common::app_with_config(pool, test_config()).await;
    let user =
        crate::common::seed_user(pool, "dev@example.test", rustrak::models::UserRole::Admin).await;
    sqlx::query("UPDATE users SET gitlab_login='dev' WHERE id=$1")
        .bind(user.id)
        .execute(pool)
        .await
        .unwrap();
    request!(
        app,
        admin,
        post,
        &run.link_path(),
        json!({"reference":"7"}),
        201
    );
    let before = run.fake.calls().len();
    for _ in 0..2 {
        run.fake.reply("PUT", ISSUE, 503, json!({}));
        run.fake.reply("POST", NOTES, 503, json!({}));
    }
    let path = format!("/api/projects/{}/issues/{}", run.project.id, run.issue.id);
    request!(
        app,
        admin,
        patch,
        &path,
        json!({"status":"resolved","assigned_to":user.id}),
        200
    );
    for text in ["First", "Second"] {
        request!(
            app,
            admin,
            post,
            &format!("{path}/comments"),
            json!({"text":text}),
            201
        );
    }
    let writes = |method: &str| {
        run.fake.calls()[before..]
            .iter()
            .filter(|c| c.method == method)
            .map(|c| c.body.clone())
            .collect::<Vec<_>>()
    };
    crate::common::eventually(|| async {
        (writes("PUT").len() == 2 && writes("POST").len() == 2).then_some(())
    })
    .await;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let stored = json!([{"author":{"id":10},"body":writes("POST")[0]["body"]}]);
    for _ in 0..2 {
        run.fake.reply("GET", NOTES, 200, stored.clone());
    }
    sqlx::query("UPDATE repository_outbox SET next_attempt=0")
        .execute(pool)
        .await
        .unwrap();
    rustrak::services::repository::outbox::retry_pending(pool)
        .await
        .unwrap();
    let puts = writes("PUT").split_off(2);
    assert_eq!(puts.len(), 2, "{puts:?}");
    assert!(puts.contains(&json!({"state_event":"close"})));
    assert!(puts.contains(&json!({"assignee_ids":[20]})));
    let notes = writes("POST").split_off(2);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0]["body"].as_str().unwrap().contains("Second"));
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM repository_outbox")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(left, 0);
}

/// GitLab closes the issue but its answer is lost, and a person reopens it
/// before the retry: the state Rustrak has cached is not GitLab's.
#[actix_web::test]
async fn a_reopen_after_a_lost_answer_still_reaches_gitlab() {
    use rustrak::models::StatusChange;
    const ISSUE: &str = "/api/v4/projects/42/issues/7";
    let run = AutoCreate::new().await;
    let pool = &run.db.pool;
    let admin = token(&run.db).await;
    let app = crate::common::app_with_config(pool, test_config()).await;
    request!(
        app,
        admin,
        post,
        &run.link_path(),
        json!({"reference":"7"}),
        201
    );
    run.fake.reply("PUT", ISSUE, 503, json!({}));
    let set = |status| {
        IssueService::change_status(pool, run.issue.id, StatusChange::Set(status, None), None)
    };
    set("resolved").await.unwrap();
    run.fake.wait_for("PUT", ISSUE).await;
    run.fake.reply("GET", ISSUE, 200, json!({"state":"closed"}));
    set("unresolved").await.unwrap();
    crate::common::eventually(|| async {
        run.fake
            .calls()
            .iter()
            .any(|c| c.method == "PUT" && c.body == json!({"state_event":"reopen"}))
            .then_some(())
    })
    .await;
}

/// Someone's edit is still uncommitted when the issue is linked: the link
/// waits for it rather than queueing the value from before.
#[cfg(feature = "postgres")]
#[actix_web::test]
async fn linking_waits_for_an_uncommitted_edit() {
    let run = AutoCreate::new().await;
    let mut edit = run.db.pool.begin().await.unwrap();
    sqlx::query("UPDATE issues SET status='resolved' WHERE id=$1")
        .bind(run.issue.id)
        .execute(&mut *edit)
        .await
        .unwrap();
    let (opened, ()) = tokio::join!(run.run(), async {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        edit.commit().await.unwrap();
    });
    opened.unwrap();
    let closed = run
        .fake
        .calls()
        .iter()
        .any(|c| c.method == "PUT" && c.body == json!({"state_event":"close"}));
    assert!(closed);
}
