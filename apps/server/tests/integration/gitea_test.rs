//! End-to-end requests against a local, in-memory Gitea. It answers as Gitea
//! 29 and Forgejo 16 were seen to: `null` for no assignees, labels by id,
//! 201 for an edit, 301 for a renamed repository, 50 items a page.
use crate::common::TestDb;
use actix_web::{App, HttpRequest, HttpResponse, HttpServer, http::StatusCode, test, web};
use hmac::{Hmac, KeyInit, Mac};
use rustrak::config::Config;
use rustrak::models::{CreateProject, Issue, Project, UserRole};
use rustrak::services::grouping::DenormalizedFields;
use rustrak::services::{IssueService, ProjectService, repository::outbox::retry_pending};
use serde_json::{Value, json};
use sha2::Sha256;
use std::collections::{BTreeMap, HashMap};
use std::net::TcpListener;
use std::sync::{Arc, Mutex, MutexGuard};

#[derive(Clone, Debug)]
struct Call {
    method: String,
    path: String,
    query: HashMap<String, String>,
}

/// What an armed fault does to the next matching request.
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    /// Refused, with nothing done.
    Refuse(u16),
    /// Done, but the answer is lost.
    Lose,
}

struct Forge {
    calls: Vec<Call>,
    faults: Vec<(&'static str, String, Fault)>,
    /// The name of repository 42, which renaming changes.
    name: String,
    /// Where people open it, which is not where Rustrak connects.
    root: String,
    issues: BTreeMap<i64, Value>,
    comments: Vec<(i64, Value)>,
    labels: Vec<Value>,
    org_labels: Vec<Value>,
    files: HashMap<String, String>,
    /// Newest first, as the API lists them.
    commits: Vec<Value>,
    down: bool,
}

pub(super) struct FakeGitea {
    url: String,
    forge: Arc<Mutex<Forge>>,
}

impl FakeGitea {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let forge = Arc::new(Mutex::new(Forge {
            calls: vec![],
            faults: vec![],
            name: "acme/web".into(),
            root: "https://git.example.com".into(),
            issues: BTreeMap::new(),
            comments: vec![],
            labels: vec![json!({"id": 5, "name": "bug"})],
            org_labels: vec![],
            files: HashMap::new(),
            commits: vec![],
            down: false,
        }));
        let data = web::Data::from(forge.clone());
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
        let fake = Self { url, forge };
        for number in [7, 8] {
            fake.open(number, json!({}));
        }
        fake
    }

    fn forge(&self) -> MutexGuard<'_, Forge> {
        self.forge.lock().unwrap()
    }

    /// Adds an issue somebody opened in Gitea.
    fn open(&self, number: i64, fields: Value) {
        let mut forge = self.forge();
        let mut issue = json!({
            "id": 9000 + number, "number": number, "title": "Bug", "body": "", "state": "open",
            "user": {"login": "dev"}, "assignees": null, "labels": [], "pull_request": null,
            "html_url": format!("{}/{}/issues/{number}", forge.root, forge.name),
        });
        for (key, value) in fields.as_object().unwrap() {
            issue[key] = value.clone();
        }
        forge.issues.insert(number, issue);
    }

    /// Edits an issue the way a person in Gitea does, with no Rustrak call.
    pub(super) fn edit(&self, number: i64, fields: Value) {
        let mut forge = self.forge();
        for (key, value) in fields.as_object().unwrap() {
            forge.issues.get_mut(&number).unwrap()[key] = value.clone();
        }
    }

    fn issue(&self, number: i64) -> Value {
        self.forge().issues[&number].clone()
    }

    fn fault(&self, method: &'static str, path: &str, fault: Fault) {
        self.forge().faults.push((method, path.into(), fault));
    }

    fn calls(&self, method: &str) -> Vec<Call> {
        let mut calls = self.forge().calls.clone();
        calls.retain(|c| c.method == method);
        calls
    }

    pub(super) async fn state(&self, number: i64, state: &str) {
        crate::common::eventually(|| async {
            (self.issue(number)["state"] == state).then_some(())
        })
        .await;
    }
}

fn repo(forge: &Forge, id: i64) -> Option<Value> {
    let repo = |name: &str, fields: Value| {
        let mut repo = json!({
            "id": id, "full_name": name, "default_branch": "trunk", "private": true,
            "archived": false, "has_issues": true,
            "html_url": format!("{}/{name}", forge.root),
            "permissions": {"admin": false, "push": true, "pull": true},
        });
        for (key, value) in fields.as_object().unwrap() {
            repo[key] = value.clone();
        }
        repo
    };
    match id {
        42 => Some(repo(&forge.name, json!({}))),
        43 => Some(repo("acme/api", json!({}))),
        44 => Some(repo(
            "acme/read-only",
            json!({"permissions": {"admin": false, "push": false, "pull": true}}),
        )),
        45 => Some(repo("acme/no-issues", json!({"has_issues": false}))),
        46 => Some(repo("acme/archived", json!({"archived": true}))),
        _ => None,
    }
}

async fn answer(
    req: HttpRequest,
    query: web::Query<HashMap<String, String>>,
    body: web::Bytes,
    forge: web::Data<Mutex<Forge>>,
) -> HttpResponse {
    let mut forge = forge.lock().unwrap();
    if forge.down {
        return HttpResponse::BadGateway().finish();
    }
    let method = req.method().to_string();
    let path = req.path().trim_start_matches("/api/v1").to_string();
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    forge.calls.push(Call {
        method: method.clone(),
        path: path.clone(),
        query: query.0.clone(),
    });
    let fault = forge
        .faults
        .iter()
        .position(|(m, p, _)| *m == method && *p == path)
        .map(|i| forge.faults.remove(i).2);
    if let Some(Fault::Refuse(status)) = fault {
        return HttpResponse::build(StatusCode::from_u16(status).unwrap())
            .json(json!({"message": "private server diagnostics"}));
    }
    let token = req.headers().get("authorization").unwrap();
    let login = match token.to_str().unwrap() {
        "token fixture" => "bot",
        "token replacement" => "other-bot",
        _ => return HttpResponse::Unauthorized().finish(),
    };
    let response = respond(&mut forge, login, &method, &path, &query, body);
    if fault == Some(Fault::Lose) {
        return HttpResponse::BadGateway().finish();
    }
    response
}

fn page(items: Vec<Value>, query: &HashMap<String, String>) -> HttpResponse {
    let number = |key: &str, default| query.get(key).map_or(default, |v| v.parse().unwrap());
    let limit: usize = std::cmp::min(number("limit", 30), 50);
    let skip = (number("page", 1) - 1) * limit;
    let items: Vec<_> = items.into_iter().skip(skip).take(limit).collect();
    HttpResponse::Ok().json(items)
}

fn respond(
    forge: &mut Forge,
    login: &str,
    method: &str,
    path: &str,
    query: &HashMap<String, String>,
    body: Value,
) -> HttpResponse {
    let ok = |value: Value| HttpResponse::Ok().json(value);
    let missing = || HttpResponse::NotFound().finish();
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    match (method, parts.as_slice()) {
        ("GET", ["user"]) => return ok(json!({"id": 10, "login": login})),
        ("GET", ["user", "repos"]) => {
            let repos = (42..=46).filter_map(|id| repo(forge, id)).collect();
            return page(repos, query);
        }
        ("GET", ["repos", "issues", "search"]) => return ok(json!([])),
        ("GET", ["repositories", id]) => {
            return repo(forge, id.parse().unwrap()).map_or_else(missing, ok);
        }
        ("GET", ["orgs", "acme", "labels"]) => return page(forge.org_labels.clone(), query),
        _ => {}
    }
    let ["repos", owner, name, rest @ ..] = parts.as_slice() else {
        return missing();
    };
    if format!("{owner}/{name}") != forge.name {
        return HttpResponse::MovedPermanently()
            .insert_header(("Location", "/api/v1/repos/elsewhere"))
            .finish();
    }
    let assignees = |body: &Value| -> Result<Option<Value>, Box<HttpResponse>> {
        let Some(logins) = body["assignees"].as_array() else {
            return Ok(None);
        };
        if logins.iter().any(|l| l != "dev" && l != "lead") {
            return Err(Box::new(HttpResponse::UnprocessableEntity().finish()));
        }
        let users: Vec<_> = logins.iter().map(|l| json!({"login": l})).collect();
        Ok(Some(if users.is_empty() {
            Value::Null
        } else {
            json!(users)
        }))
    };
    match (method, rest) {
        ("GET", ["assignees"]) => ok(json!([{"login": "dev"}, {"login": "lead"}])),
        ("GET", ["raw", file @ ..]) => match forge.files.get(&file.join("/")) {
            Some(text) => HttpResponse::Ok().body(text.clone()),
            None => missing(),
        },
        ("GET", ["labels"]) => page(forge.labels.clone(), query),
        ("POST", ["labels"]) => {
            let label = json!({"id": 100 + forge.labels.len(), "name": body["name"]});
            forge.labels.push(label.clone());
            HttpResponse::Created().json(label)
        }
        ("GET", ["commits"]) => {
            if query.get("not").is_some_and(|sha| sha.starts_with("dead")) {
                return HttpResponse::InternalServerError().finish();
            }
            let new = forge
                .commits
                .iter()
                .take_while(|c| Some(c["sha"].as_str().unwrap()) != query.get("not").map(|s| &**s))
                .cloned()
                .collect();
            page(new, query)
        }
        ("GET", ["issues"]) => {
            assert_eq!(query["type"], "issues");
            assert_eq!(query["state"], "all");
            let items = forge
                .issues
                .values()
                .rev()
                .filter(|i| i["user"]["login"] == query["created_by"].as_str())
                .cloned()
                .collect();
            page(items, query)
        }
        ("POST", ["issues"]) => {
            let assigned = match assignees(&body) {
                Ok(assigned) => assigned.unwrap_or(Value::Null),
                Err(refused) => return *refused,
            };
            if !body["labels"]
                .as_array()
                .is_none_or(|l| l.iter().all(Value::is_i64))
            {
                return HttpResponse::UnprocessableEntity().finish();
            }
            let number = forge.issues.keys().max().unwrap_or(&0) + 1;
            let issue = json!({
                "id": 9000 + number, "number": number, "title": body["title"],
                "body": body["body"], "state": "open", "user": {"login": login},
                "assignees": assigned, "labels": body["labels"], "pull_request": null,
                "html_url": format!("{}/{}/issues/{number}", forge.root, forge.name),
            });
            forge.issues.insert(number, issue.clone());
            HttpResponse::Created().json(issue)
        }
        ("GET", ["issues", "comments", id]) => {
            let found = forge
                .comments
                .iter()
                .find(|(_, c)| c["id"].as_i64() == id.parse().ok());
            let Some((number, comment)) = found else {
                return missing();
            };
            let mut comment = comment.clone();
            let issue = &forge.issues[number]["html_url"];
            comment["issue_url"] = issue.clone();
            comment["html_url"] = json!(format!("{}#issuecomment-{id}", issue.as_str().unwrap()));
            ok(comment)
        }
        (_, ["issues", number, rest @ ..]) => {
            let number: i64 = number.parse().unwrap();
            if !forge.issues.contains_key(&number) {
                return missing();
            }
            match (method, rest) {
                ("GET", []) => ok(forge.issues[&number].clone()),
                ("PATCH", []) => {
                    let assigned = match assignees(&body) {
                        Ok(assigned) => assigned,
                        Err(refused) => return *refused,
                    };
                    let issue = forge.issues.get_mut(&number).unwrap();
                    if let Some(assigned) = assigned {
                        issue["assignees"] = assigned;
                    }
                    if body["state"].is_string() {
                        issue["state"] = body["state"].clone();
                    }
                    HttpResponse::Created().json(issue)
                }
                ("GET", ["comments"]) => {
                    let all = forge.comments.iter().filter(|(n, _)| *n == number);
                    ok(all.map(|(_, c)| c.clone()).collect())
                }
                ("POST", ["comments"]) => {
                    let comment = json!({
                        "id": 500 + forge.comments.len(), "body": body["body"],
                        "user": {"login": login},
                    });
                    forge.comments.push((number, comment.clone()));
                    HttpResponse::Created().json(comment)
                }
                _ => missing(),
            }
        }
        _ => missing(),
    }
}

macro_rules! request {
    ($app:expr,$token:expr,$method:ident,$path:expr,$body:expr,$status:expr) => {{
        let req = test::TestRequest::$method()
            .uri(&$path)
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

fn config() -> Config {
    Config {
        public_url: Some("https://rustrak.example.com".to_string()),
        ..crate::common::config()
    }
}

async fn issue(db: &TestDb, project_id: i32, culprit_file: &str) -> Issue {
    IssueService::create(
        &db.pool,
        project_id,
        chrono::Utc::now(),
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

/// A project, an admin whose Gitea username is `dev`, and a fake Gitea.
pub(super) struct World {
    pub(super) db: TestDb,
    pub(super) gitea: FakeGitea,
    pub(super) project: Project,
    user: i32,
    pub(super) token: String,
}

impl World {
    pub(super) async fn new() -> Self {
        let db = TestDb::new().await;
        let project = ProjectService::create(
            &db.pool,
            CreateProject {
                name: "Web".to_string(),
                slug: Some("web".to_string()),
                platform: None,
            },
        )
        .await
        .unwrap();
        let user = crate::common::seed_user(&db.pool, "owner@example.test", UserRole::Admin)
            .await
            .id;
        let token = crate::common::token_for(&db.pool, user).await;
        let gitea = FakeGitea::start().await;
        Self {
            db,
            gitea,
            project,
            user,
            token,
        }
    }

    /// Connects Gitea, points the project at `acme/web`, and returns the
    /// webhook secret.
    pub(super) async fn connect(&self, settings: Value) -> String {
        let app = crate::common::app_with_config(&self.db.pool, config()).await;
        let status = request!(
            app,
            self.token,
            put,
            "/api/gitea",
            json!({"web_url": self.gitea.url, "access_token": "fixture"}),
            200
        );
        let mut body = json!({"repo_id": 42});
        for (key, value) in settings.as_object().unwrap() {
            body[key] = value.clone();
        }
        request!(app, self.token, put, self.path("/gitea"), body, 200);
        request!(
            app,
            self.token,
            put,
            "/api/gitea/me",
            json!({"login": "@dev"}),
            200
        );
        status["webhook_secret"].as_str().unwrap().to_owned()
    }

    pub(super) fn path(&self, rest: &str) -> String {
        format!("/api/projects/{}{rest}", self.project.id)
    }

    /// An issue linked to `acme/web#7`, once Gitea has the backlink.
    pub(super) async fn linked(&self) -> Issue {
        let issue = issue(&self.db, self.project.id, "/app/src/main.rs").await;
        self.link(&issue, "7").await;
        issue
    }

    async fn link(&self, issue: &Issue, reference: &str) -> Value {
        let app = crate::common::app_with_config(&self.db.pool, config()).await;
        request!(
            app,
            self.token,
            post,
            self.path(&format!("/issues/{}/gitea/links", issue.id)),
            json!({"reference": reference}),
            201
        )
    }

    async fn current(&self, issue: &Issue) -> Issue {
        IssueService::get_by_id(&self.db.pool, issue.id)
            .await
            .unwrap()
    }

    /// Waits until nothing is left to send.
    pub(super) async fn drained(&self) {
        crate::common::eventually(|| async {
            sqlx::query_scalar::<_, bool>("SELECT NOT EXISTS(SELECT 1 FROM repository_outbox)")
                .fetch_one(&self.db.pool)
                .await
                .unwrap()
                .then_some(())
        })
        .await;
    }
}

#[actix_web::test]
async fn connecting_shows_the_webhook_secret_once_and_never_the_token() {
    let w = World::new().await;
    let app = crate::common::app_with_config(&w.db.pool, config()).await;
    let connect = |url: &str, token: &str| json!({"web_url": url, "access_token": token});
    for (url, token) in [
        (w.gitea.url.as_str(), "wrong"),
        (w.gitea.url.as_str(), ""),
        ("http://git.example.com", "fixture"),
        ("https://169.254.169.254", "fixture"),
    ] {
        request!(app, w.token, put, "/api/gitea", connect(url, token), 400);
    }
    let empty = request!(app, w.token, get, "/api/gitea", json!({}), 200);
    assert_eq!(empty["web_url"], Value::Null);
    assert_eq!(
        empty["webhook_url"],
        "https://rustrak.example.com/api/gitea/webhook"
    );

    let input = connect(&format!("{}/", w.gitea.url), "fixture");
    let status = request!(app, w.token, put, "/api/gitea", input, 200);
    assert_eq!(status["username"], "bot");
    let secret = status["webhook_secret"].as_str().unwrap();
    assert!(secret.len() >= 32);
    assert!(!status.to_string().contains("fixture"));
    let status = request!(app, w.token, get, "/api/gitea", json!({}), 200);
    assert_eq!(status["webhook_secret"], Value::Null);
    assert_eq!(status["web_url"], w.gitea.url);

    // The same instance again only replaces the token: the webhooks already
    // set up in Gitea keep working.
    let input = connect(&w.gitea.url, "replacement");
    let status = request!(app, w.token, put, "/api/gitea", input, 200);
    assert_eq!(status["username"], "other-bot");
    assert_eq!(status["webhook_secret"], Value::Null);
    let other = FakeGitea::start().await;
    let input = connect(&other.url, "fixture");
    request!(app, w.token, put, "/api/gitea", input, 409);

    let rotated = request!(
        app,
        w.token,
        post,
        "/api/gitea/webhook-secret",
        json!({}),
        200
    );
    assert_ne!(rotated["webhook_secret"].as_str().unwrap(), secret);
    request!(app, w.token, post, "/api/gitea/test", json!({}), 204);
    w.gitea.forge().down = true;
    request!(app, w.token, post, "/api/gitea/test", json!({}), 500);
    request!(app, w.token, delete, "/api/gitea", json!({}), 204);
    request!(app, w.token, post, "/api/gitea/test", json!({}), 404);
}

#[actix_web::test]
async fn a_project_takes_only_a_repository_the_account_can_write_to() {
    let w = World::new().await;
    w.connect(json!({})).await;
    let app = crate::common::app_with_config(&w.db.pool, config()).await;
    let listed = format!("/api/gitea/repositories?project_id={}", w.project.id);
    let listed = request!(app, w.token, get, listed, json!({}), 200);
    let names: Vec<_> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|r| &r["full_name"])
        .collect();
    assert_eq!(names, ["acme/api", "acme/web"]);
    // 45 has its issues off, 47 is not there at all.
    for id in [44, 45, 46, 47] {
        request!(
            app,
            w.token,
            put,
            w.path("/gitea"),
            json!({"repo_id": id}),
            400
        );
    }
    w.gitea.forge().files.insert(
        ".forgejo/CODEOWNERS".into(),
        "src/.* @dev @acme/core".into(),
    );
    let saved = request!(
        app,
        w.token,
        put,
        w.path("/gitea"),
        json!({"repo_id": 42, "code_mappings": [{"stack_root": "/app/", "source_root": ""}]}),
        200
    );
    assert_eq!(saved["repo_full_name"], "acme/web");
    assert_eq!(saved["html_url"], "https://git.example.com/acme/web");
    assert_eq!(saved["codeowners_rules"], Value::Null);
    let synced = request!(
        app,
        w.token,
        post,
        w.path("/gitea/codeowners"),
        json!({}),
        200
    );
    assert_eq!(synced["codeowners_rules"], 1);
    let issue = issue(&w.db, w.project.id, "/app/src/main.rs").await;
    let code = w.path(&format!("/issues/{}/gitea", issue.id));
    let details = request!(app, w.token, get, code, json!({}), 200);
    assert_eq!(details["owners"], json!(["@acme/core", "@dev"]));
    assert_eq!(details["repository_bound"], true);
    request!(app, w.token, delete, w.path("/gitea"), json!({}), 204);
    let none = request!(app, w.token, get, w.path("/gitea"), json!({}), 200);
    assert_eq!(none, Value::Null);
}

#[actix_web::test]
async fn an_issue_links_by_number_reference_or_url_and_leaves_one_comment() {
    let w = World::new().await;
    w.connect(json!({})).await;
    let app = crate::common::app_with_config(&w.db.pool, config()).await;
    let issue = issue(&w.db, w.project.id, "main.rs").await;
    w.gitea.open(9, json!({"pull_request": {"merged": false}}));
    let links = w.path(&format!("/issues/{}/gitea/links", issue.id));
    for (reference, status) in [
        ("", 400),
        ("0", 400),
        ("seven", 400),
        ("acme/api#7", 400),
        ("https://git.example.com/acme/web/pulls/7", 400),
        ("https://elsewhere.example.com/acme/web/issues/7", 400),
        ("9", 400),
        ("99", 404),
    ] {
        let input = json!({"reference": reference});
        request!(app, w.token, post, links, input, status);
    }
    let link = w
        .link(
            &issue,
            "https://git.example.com/acme/web/issues/7#issuecomment-3",
        )
        .await;
    assert_eq!(link["number"], 7);
    assert_eq!(link["url"], "https://git.example.com/acme/web/issues/7");
    request!(app, w.token, post, links, json!({"reference": "#7"}), 409);
    w.link(&issue, "ACME/web#8").await;
    w.drained().await;
    let comments = w.gitea.forge().comments.clone();
    assert_eq!(comments.len(), 2);
    let text = comments[0].1["body"].as_str().unwrap();
    let back = format!("/projects/{}/issues/{}", w.project.id, issue.id);
    assert!(text.contains("[WEB-1](") && text.contains(&back), "{text}");

    let one = format!("{links}/{}", link["id"]);
    request!(app, w.token, delete, one, json!({}), 204);
    request!(app, w.token, delete, one, json!({}), 404);
    let code = w.path(&format!("/issues/{}/gitea", issue.id));
    let details = request!(app, w.token, get, code, json!({}), 200);
    assert_eq!(details["links"].as_array().unwrap().len(), 1);
}

#[actix_web::test]
async fn a_new_issue_takes_the_template_and_finds_or_makes_its_labels() {
    let w = World::new().await;
    w.connect(
        json!({"issue_template": {"title_prefix": "[web] ", "labels": ["Bug", "crash", "ops"]}}),
    )
    .await;
    let app = crate::common::app_with_config(&w.db.pool, config()).await;
    request!(
        app,
        w.token,
        put,
        "/api/gitea/issue-template",
        json!({"title_prefix": "[all] ", "body_footer": "cc @lead"}),
        200
    );
    w.gitea.forge().org_labels = vec![json!({"id": 77, "name": "ops"})];
    let issue = issue(&w.db, w.project.id, "main.rs").await;
    let url = w.path(&format!("/issues/{}", issue.id));
    let assign = json!({"assigned_to": w.user});
    request!(app, w.token, patch, url, assign, 200);
    let draft = request!(
        app,
        w.token,
        get,
        format!("{url}/gitea/draft"),
        json!({}),
        200
    );
    assert!(
        draft["title"]
            .as_str()
            .unwrap()
            .starts_with("[web] TypeError")
    );
    assert!(draft["body"].as_str().unwrap().ends_with("cc @lead"));
    assert_eq!(draft["assignee"], "dev");
    assert_eq!(draft["assignees"], json!(["dev", "lead"]));

    let create = format!("{url}/gitea/issues");
    let link = request!(app, w.token, post, create, json!({}), 201);
    assert_eq!(link["number"], 9);
    let made = w.gitea.issue(9);
    // `bug` is matched whatever its case, `ops` is the organization's, and
    // only `crash` had to be made.
    assert_eq!(made["labels"], json!([5, 101, 77]));
    assert_eq!(made["assignees"], json!([{"login": "dev"}]));
    assert_eq!(w.gitea.forge().labels.len(), 2);

    let input = json!({"title": "Mine", "body": "", "labels": [], "assignee": ""});
    request!(app, w.token, post, create, input, 201);
    let made = w.gitea.issue(10);
    assert_eq!(
        (&made["title"], &made["body"]),
        (&json!("Mine"), &json!(""))
    );
    assert_eq!(made["assignees"], Value::Null);
    let input = json!({"assignee": "stranger"});
    request!(app, w.token, post, create, input, 400);
}

impl World {
    /// Edits an issue the way the dashboard does.
    async fn patch(&self, issue: &Issue, body: Value) {
        let app = crate::common::app_with_config(&self.db.pool, config()).await;
        let path = self.path(&format!("/issues/{}", issue.id));
        request!(app, self.token, patch, path, body, 200);
    }

    async fn comment(&self, issue: &Issue, text: &str) {
        let app = crate::common::app_with_config(&self.db.pool, config()).await;
        let path = self.path(&format!("/issues/{}/comments", issue.id));
        request!(app, self.token, post, path, json!({ "text": text }), 201);
    }

    /// Runs the recovery worker as if every wait were over.
    async fn retry(&self) {
        sqlx::query("UPDATE repository_outbox SET next_attempt=0")
            .execute(&self.db.pool)
            .await
            .unwrap();
        retry_pending(&self.db.pool).await.unwrap();
    }
}

#[actix_web::test]
async fn status_assignee_and_comments_reach_the_linked_issue() {
    let w = World::new().await;
    w.connect(json!({})).await;
    let issue = w.linked().await;
    w.patch(&issue, json!({"status": "resolved", "assigned_to": w.user}))
        .await;
    w.comment(&issue, "Fixed in the next release").await;
    w.drained().await;
    let remote = w.gitea.issue(7);
    assert_eq!(remote["state"], "closed");
    assert_eq!(remote["assignees"], json!([{"login": "dev"}]));
    let (number, comment) = w.gitea.forge().comments[1].clone();
    let text = comment["body"].as_str().unwrap();
    assert_eq!(number, 7);
    assert!(
        text.starts_with("**@dev** commented in Rustrak:\n\nFixed in the next release"),
        "{text}"
    );

    // Someone with no Gitea username leaves the issue there as it is, and
    // only nobody clears it.
    let other = crate::common::seed_user(&w.db.pool, "other@example.test", UserRole::Admin).await;
    w.patch(&issue, json!({"assigned_to": other.id})).await;
    w.drained().await;
    assert_eq!(w.gitea.issue(7)["assignees"], json!([{"login": "dev"}]));
    w.patch(&issue, json!({"status": "unresolved", "assigned_to": null}))
        .await;
    w.drained().await;
    assert_eq!(w.gitea.issue(7)["state"], "open");
    assert_eq!(w.gitea.issue(7)["assignees"], Value::Null);
}

#[actix_web::test]
async fn what_gitea_already_has_is_not_written_again() {
    let w = World::new().await;
    w.connect(json!({})).await;
    let issue = w.linked().await;
    w.gitea.edit(
        7,
        json!({"state": "closed", "assignees": [{"login": "dev"}]}),
    );
    w.patch(&issue, json!({"status": "resolved", "assigned_to": w.user}))
        .await;
    w.drained().await;
    assert!(w.gitea.calls("PATCH").is_empty());
}

#[actix_web::test]
async fn an_outage_keeps_the_last_value_until_gitea_answers() {
    let w = World::new().await;
    w.connect(json!({})).await;
    let issue = w.linked().await;
    w.gitea.forge().down = true;
    w.patch(&issue, json!({"status": "resolved"})).await;
    w.patch(&issue, json!({"status": "unresolved"})).await;
    w.patch(&issue, json!({"status": "resolved"})).await;
    w.comment(&issue, "Still here").await;
    w.retry().await;
    w.gitea.forge().down = false;
    w.retry().await;
    w.drained().await;
    assert_eq!(w.gitea.issue(7)["state"], "closed");
    assert_eq!(w.gitea.calls("PATCH").len(), 1);
    assert_eq!(w.gitea.forge().comments.len(), 2);
}

#[actix_web::test]
async fn a_lost_answer_never_posts_the_comment_twice() {
    let w = World::new().await;
    w.connect(json!({})).await;
    let issue = w.linked().await;
    let path = "/repos/acme/web/issues/7/comments";
    w.gitea.fault("POST", path, Fault::Lose);
    w.comment(&issue, "Once").await;
    crate::common::eventually(|| async { (w.gitea.forge().comments.len() == 2).then_some(()) })
        .await;
    crate::common::eventually(|| async {
        sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM repository_outbox WHERE next_attempt>0)",
        )
        .fetch_one(&w.db.pool)
        .await
        .unwrap()
        .then_some(())
    })
    .await;
    w.retry().await;
    w.drained().await;
    assert_eq!(w.gitea.forge().comments.len(), 2);

    // Refused outright, it was not posted, and the retry posts it.
    w.gitea.fault("POST", path, Fault::Refuse(503));
    w.comment(&issue, "Twice").await;
    crate::common::eventually(|| async { w.gitea.forge().faults.is_empty().then_some(()) }).await;
    crate::common::eventually(|| async {
        w.retry().await;
        (w.gitea.forge().comments.len() == 3).then_some(())
    })
    .await;
    w.drained().await;
}

#[actix_web::test]
async fn a_renamed_repository_is_followed() {
    let w = World::new().await;
    w.connect(json!({})).await;
    let issue = w.linked().await;
    w.gitea.forge().name = "acme/site".into();
    w.patch(&issue, json!({"status": "resolved"})).await;
    w.drained().await;
    assert_eq!(w.gitea.issue(7)["state"], "closed");
    let app = crate::common::app_with_config(&w.db.pool, config()).await;
    let saved = request!(app, w.token, get, w.path("/gitea"), json!({}), 200);
    assert_eq!(saved["repo_full_name"], "acme/site");
}

#[actix_web::test]
async fn a_link_syncs_only_while_its_repository_is_connected() {
    let w = World::new().await;
    w.connect(json!({})).await;
    let issue = w.linked().await;
    let app = crate::common::app_with_config(&w.db.pool, config()).await;
    // Another repository: the link stays, and nothing goes to it.
    request!(
        app,
        w.token,
        put,
        w.path("/gitea"),
        json!({"repo_id": 43}),
        200
    );
    w.patch(&issue, json!({"status": "resolved"})).await;
    w.drained().await;
    assert_eq!(w.gitea.issue(7)["state"], "open");
    let code = w.path(&format!("/issues/{}/gitea", issue.id));
    let details = request!(app, w.token, get, code, json!({}), 200);
    assert_eq!(details["links"][0]["number"], 7);
    // The same instance again, and it carries on.
    request!(app, w.token, delete, "/api/gitea", json!({}), 204);
    let me = request!(app, w.token, get, "/api/gitea/me", json!({}), 200);
    assert_eq!(me["login"], Value::Null);
    w.connect(json!({})).await;
    w.patch(&issue, json!({"status": "unresolved"})).await;
    w.patch(&issue, json!({"status": "resolved"})).await;
    w.drained().await;
    assert_eq!(w.gitea.issue(7)["state"], "closed");
}

/// What Gitea sends. The issue in it is deliberately bare: a webhook only
/// says where to look.
pub(super) fn hook(event: &str, payload: &Value, secret: &str) -> test::TestRequest {
    let body = payload.to_string();
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(body.as_bytes());
    test::TestRequest::post()
        .uri("/api/gitea/webhook")
        .insert_header(("Content-Type", "application/json"))
        .insert_header(("X-Gitea-Event", event))
        .insert_header((
            "X-Gitea-Signature",
            hex::encode(mac.finalize().into_bytes()),
        ))
        .set_payload(body)
}

pub(super) fn issue_hook(action: &str, number: i64) -> Value {
    json!({
        "action": action, "number": number, "issue": {"number": number},
        "repository": {"id": 42, "full_name": "acme/web"}, "sender": {"login": "dev"},
    })
}

impl World {
    pub(super) async fn send(&self, request: test::TestRequest) -> u16 {
        let app = crate::common::app_with_config(&self.db.pool, config()).await;
        test::call_service(&app, request.to_request())
            .await
            .status()
            .as_u16()
    }

    async fn activity(&self, issue: &Issue, kind: &str) -> Vec<Value> {
        let rows: Vec<String> = sqlx::query_scalar(
            "SELECT data FROM issue_activity WHERE issue_id=$1 AND type=$2 ORDER BY id",
        )
        .bind(issue.id)
        .bind(kind)
        .fetch_all(&self.db.pool)
        .await
        .unwrap();
        rows.iter()
            .map(|row| serde_json::from_str(row).unwrap())
            .collect()
    }
}

#[actix_web::test]
async fn only_a_signed_webhook_is_read() {
    let w = World::new().await;
    let closed = issue_hook("closed", 7);
    assert_eq!(w.send(hook("issues", &closed, "any")).await, 404);
    let secret = w.connect(json!({})).await;
    let issue = w.linked().await;
    w.gitea.edit(7, json!({"state": "closed"}));
    assert_eq!(w.send(hook("issues", &closed, "wrong")).await, 401);
    let unsigned = test::TestRequest::post()
        .uri("/api/gitea/webhook")
        .insert_header(("X-Gitea-Event", "issues"))
        .set_payload(closed.to_string());
    assert_eq!(w.send(unsigned).await, 401);
    assert_eq!(w.current(&issue).await.status, "unresolved");
    // Signed, but nothing Rustrak has a use for.
    assert_eq!(w.send(hook("release", &json!({}), &secret)).await, 204);
    let mut elsewhere = closed.clone();
    elsewhere["repository"]["id"] = json!(43);
    assert_eq!(w.send(hook("issues", &elsewhere, &secret)).await, 204);
    assert_eq!(w.current(&issue).await.status, "unresolved");
    assert_eq!(w.send(hook("issues", &closed, &secret)).await, 204);
    assert_eq!(w.current(&issue).await.status, "resolved");
    let app = crate::common::app_with_config(&w.db.pool, config()).await;
    let status = request!(app, w.token, get, "/api/gitea", json!({}), 200);
    assert!(status["last_webhook_at"].is_string());
}

#[actix_web::test]
async fn an_edit_in_gitea_reaches_the_issue_as_it_is_now() {
    let w = World::new().await;
    let secret = w.connect(json!({})).await;
    let issue = w.linked().await;
    w.gitea.edit(
        7,
        json!({"state": "closed", "title": "Login fails", "assignees": [{"login": "DEV"}]}),
    );
    // Gitea sends one per change, and says nothing of the others.
    for action in ["assigned", "closed", "closed"] {
        let hook = hook("issues", &issue_hook(action, 7), &secret);
        assert_eq!(w.send(hook).await, 204);
    }
    let now = w.current(&issue).await;
    assert_eq!(
        (now.status.as_str(), now.assigned_to),
        ("resolved", Some(w.user))
    );
    let changed = w.activity(&issue, "set_status").await;
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0]["source"], "gitea");
    assert_eq!(changed[0]["author"], "dev");
    assert_eq!(w.activity(&issue, "gitea_assign").await.len(), 1);
    let app = crate::common::app_with_config(&w.db.pool, config()).await;
    let code = w.path(&format!("/issues/{}/gitea", issue.id));
    let details = request!(app, w.token, get, code, json!({}), 200);
    assert_eq!(details["links"][0]["title"], "Login fails");
    assert_eq!(details["links"][0]["state"], "closed");

    // An old delivery sent again says closed, but the issue is open by now.
    w.gitea.edit(7, json!({"state": "open"}));
    w.send(hook("issues", &issue_hook("closed", 7), &secret))
        .await;
    assert_eq!(w.current(&issue).await.status, "unresolved");
    // Somebody Rustrak does not know changes nothing; nobody clears it.
    w.gitea
        .edit(7, json!({"assignees": [{"login": "stranger"}]}));
    w.send(hook("issues", &issue_hook("assigned", 7), &secret))
        .await;
    assert_eq!(w.current(&issue).await.assigned_to, Some(w.user));
    w.gitea.edit(7, json!({"assignees": null}));
    w.send(hook("issues", &issue_hook("edited", 7), &secret))
        .await;
    assert_eq!(w.current(&issue).await.assigned_to, Some(w.user));
    w.send(hook("issues", &issue_hook("unassigned", 7), &secret))
        .await;
    assert_eq!(w.current(&issue).await.assigned_to, None);
    // Nothing here came from Rustrak, so nothing goes back.
    w.drained().await;
    assert!(w.gitea.calls("PATCH").is_empty());
}

#[actix_web::test]
async fn rustraks_own_writes_do_not_come_back() {
    let w = World::new().await;
    let secret = w.connect(json!({})).await;
    let issue = w.linked().await;
    w.patch(&issue, json!({"status": "resolved", "assigned_to": w.user}))
        .await;
    w.comment(&issue, "On it").await;
    w.drained().await;
    let before = w.activity(&issue, "note").await.len();
    for action in ["closed", "assigned"] {
        w.send(hook("issues", &issue_hook(action, 7), &secret))
            .await;
    }
    for id in [500, 501] {
        let mut payload = issue_hook("created", 7);
        payload["comment"] = json!({ "id": id });
        assert_eq!(w.send(hook("issue_comment", &payload, &secret)).await, 204);
    }
    assert_eq!(w.activity(&issue, "note").await.len(), before);
    assert!(w.activity(&issue, "gitea_assign").await.is_empty());
    let changed = w.activity(&issue, "set_status").await;
    assert!(changed.iter().all(|a| a["source"].is_null()), "{changed:?}");
}

#[actix_web::test]
async fn an_edit_still_waiting_to_be_sent_wins_over_a_webhook() {
    let w = World::new().await;
    let secret = w.connect(json!({})).await;
    let issue = w.linked().await;
    w.gitea
        .fault("PATCH", "/repos/acme/web/issues/7", Fault::Refuse(503));
    w.patch(&issue, json!({"status": "resolved"})).await;
    crate::common::eventually(|| async { w.gitea.forge().faults.is_empty().then_some(()) }).await;
    w.gitea.edit(7, json!({"title": "Renamed"}));
    w.send(hook("issues", &issue_hook("edited", 7), &secret))
        .await;
    assert_eq!(w.current(&issue).await.status, "resolved");
    crate::common::eventually(|| async {
        w.retry().await;
        (w.gitea.issue(7)["state"] == "closed").then_some(())
    })
    .await;
}

#[actix_web::test]
async fn a_comment_is_copied_once_with_its_author() {
    let w = World::new().await;
    let secret = w.connect(json!({})).await;
    let issue = w.linked().await;
    let say = |number: i64, id: i64, body: &str| {
        let comment = json!({"id": id, "body": body, "user": {"login": "lead"}});
        w.gitea.forge().comments.push((number, comment));
    };
    say(7, 900, "Seen in 2.1 too");
    say(8, 901, "Another issue");
    let created = |number: i64, id: i64| {
        let mut payload = issue_hook("created", number);
        payload["comment"] = json!({"id": id, "body": "Forged"});
        payload
    };
    for payload in [
        created(7, 900),
        created(7, 900),
        // Of an issue that is not linked, by itself and passed off as one of 7's.
        created(8, 901),
        created(7, 901),
        // Deleted before Rustrak could read it.
        created(7, 999),
    ] {
        assert_eq!(w.send(hook("issue_comment", &payload, &secret)).await, 204);
    }
    let mut edited = created(7, 900);
    edited["action"] = json!("edited");
    w.send(hook("issue_comment", &edited, &secret)).await;
    let notes = w.activity(&issue, "note").await;
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0]["text"], "Seen in 2.1 too");
    assert_eq!(
        (&notes[0]["author"], &notes[0]["source"]),
        (&json!("lead"), &json!("gitea"))
    );
    assert_eq!(
        notes[0]["url"],
        "https://git.example.com/acme/web/issues/7#issuecomment-900"
    );
}

#[actix_web::test]
async fn a_change_in_gitea_reaches_the_other_linked_issues() {
    use super::github_test::{self as hub, FakeGitHub};
    let w = World::new().await;
    let secret = w.connect(json!({})).await;
    let issue = w.linked().await;
    w.link(&issue, "8").await;
    let github = FakeGitHub::start().await;
    hub::connect(&w.db, &github, w.project.id).await;
    hub::link_12(&w.db, issue.id).await;
    w.gitea.edit(7, json!({"state": "closed"}));
    w.send(hook("issues", &issue_hook("closed", 7), &secret))
        .await;
    w.gitea.state(8, "closed").await;
    crate::common::eventually(|| async {
        github
            .issue_writes()
            .iter()
            .any(|body| body["state"] == "closed")
            .then_some(())
    })
    .await;
    w.drained().await;
    // The one it came from is left alone.
    let edited: Vec<_> = w.gitea.calls("PATCH").into_iter().map(|c| c.path).collect();
    assert_eq!(edited, ["/repos/acme/web/issues/8"]);

    // And a change on GitHub reaches both.
    let reopened = hub::github_issue_event("reopened", "octocat");
    let app = crate::common::app_with_config(&w.db.pool, config()).await;
    let res = test::call_service(&app, hub::webhook("issues", &reopened, "whs").to_request());
    assert_eq!(res.await.status(), 204);
    w.gitea.state(7, "open").await;
    w.gitea.state(8, "open").await;
}

fn sha(n: usize) -> String {
    format!("{n:040x}")
}

/// Commit `n`, as `GET /commits` lists it.
fn commit(n: usize, message: &str, file: &str) -> Value {
    json!({
        "sha": sha(n), "html_url": format!("https://git.example.com/acme/web/commit/{}", sha(n)),
        "commit": {
            "message": format!("{message}\n"),
            "author": {"name": "Dev", "date": "2020-01-01T00:00:00Z"},
            "committer": {"name": "Dev", "date": chrono::Utc::now() - chrono::Duration::hours(1)},
        },
        "author": {"login": "dev"}, "files": [{"filename": file, "status": "modified"}],
    })
}

/// A push of everything up to commit `after`. Gitea lists at most five
/// commits in it, so the count is all there is to go by.
fn push_hook(before: &str, after: usize, total: usize) -> Value {
    json!({
        "ref": "refs/heads/trunk", "before": before, "after": sha(after),
        "total_commits": total, "commits": [],
        "repository": {"id": 42, "full_name": "acme/web"}, "sender": {"login": "dev"},
    })
}

#[actix_web::test]
async fn a_push_resolves_what_its_commits_fix_and_names_the_suspects() {
    let w = World::new().await;
    let secret = w.connect(json!({})).await;
    let issue = w.linked().await;
    // Sixty new commits take two pages, and the fix is on the second.
    let mut commits = vec![commit(61, "Tidy up", "web/other.ts")];
    commits.extend((3..61).rev().map(|n| commit(n, "More", "README.md")));
    commits.push(commit(2, "Guard it\n\nFixes WEB-1", "src/main.rs"));
    commits.push(commit(1, "Old, fixes WEB-1", "src/main.rs"));
    w.gitea.forge().commits = commits;

    let mut branch = push_hook(&sha(1), 61, 60);
    branch["ref"] = json!("refs/heads/feature");
    assert_eq!(w.send(hook("push", &branch, &secret)).await, 204);
    assert_eq!(w.current(&issue).await.status, "unresolved");

    let pushed = push_hook(&sha(1), 61, 60);
    assert_eq!(w.send(hook("push", &pushed, &secret)).await, 204);
    assert_eq!(w.current(&issue).await.status, "resolved");
    w.gitea.state(7, "closed").await;
    let changed = w.activity(&issue, "set_status").await;
    assert_eq!(changed[0]["commit"]["sha"], sha(2));
    assert_eq!(changed[0]["source"], "gitea");
    let app = crate::common::app_with_config(&w.db.pool, config()).await;
    let code = w.path(&format!("/issues/{}/gitea", issue.id));
    let details = request!(app, w.token, get, code, json!({}), 200);
    let suspects = details["suspect_commits"].as_array().unwrap();
    assert_eq!(suspects.len(), 1, "{suspects:?}");
    assert_eq!(suspects[0]["author_login"], "dev");
    assert_eq!(suspects[0]["message"], "Guard it\n\nFixes WEB-1");

    // The issue comes back, and the same delivery again does not resolve it.
    w.patch(&issue, json!({"status": "unresolved"})).await;
    assert_eq!(w.send(hook("push", &pushed, &secret)).await, 204);
    assert_eq!(w.current(&issue).await.status, "unresolved");
}

#[actix_web::test]
async fn a_push_whose_start_is_gone_reads_only_what_was_pushed() {
    let w = World::new().await;
    let secret = w.connect(json!({})).await;
    let issue = w.linked().await;
    w.gitea.forge().commits = vec![
        commit(3, "Rewritten", "a"),
        commit(2, "Fixes WEB-1", "a"),
        commit(1, "Base", "a"),
    ];
    // A deleted branch has nothing to read.
    let mut deleted = push_hook(&sha(2), 3, 0);
    deleted["after"] = json!("0".repeat(40));
    assert_eq!(w.send(hook("push", &deleted, &secret)).await, 204);
    // A force push: Gitea answers 500 for a commit it no longer has.
    let gone = "dead".repeat(10);
    w.send(hook("push", &push_hook(&gone, 3, 1), &secret)).await;
    assert_eq!(w.current(&issue).await.status, "unresolved");
    // The first push of a branch starts at zeros.
    let first = push_hook(&"0".repeat(40), 3, 3);
    assert_eq!(w.send(hook("push", &first, &secret)).await, 204);
    assert_eq!(w.current(&issue).await.status, "resolved");
}

impl World {
    /// Digests the project's error once more, as an SDK's event does.
    async fn event(&self, environment: &str, event_id: usize) {
        let id = format!("{event_id:032x}");
        super::github_test::digest_id(&self.db, self.project.id, environment, &id).await;
    }

    async fn first_issue(&self) -> Issue {
        sqlx::query_as("SELECT * FROM issues ORDER BY digest_order LIMIT 1")
            .fetch_one(&self.db.pool)
            .await
            .unwrap()
    }

    /// The one link the first issue ends up with.
    async fn opened(&self) -> Value {
        let id = self.first_issue().await.id;
        crate::common::eventually(|| async {
            let app = crate::common::app_with_config(&self.db.pool, config()).await;
            let path = self.path(&format!("/issues/{id}/gitea"));
            let details = request!(app, self.token, get, path, json!({}), 200);
            details["links"].get(0).cloned()
        })
        .await
    }
}

#[actix_web::test]
async fn a_new_error_opens_an_issue_and_its_status_follows() {
    let w = World::new().await;
    let secret = w
        .connect(json!({
            "auto_create_issues": true,
            "auto_create_conditions": {"environments": ["production"]},
        }))
        .await;
    w.event("staging", 1).await;
    w.drained().await;
    assert!(w.gitea.calls("POST").is_empty());
    sqlx::query("DELETE FROM issues")
        .execute(&w.db.pool)
        .await
        .unwrap();

    w.event("production", 2).await;
    let link = w.opened().await;
    assert_eq!(link["number"], 9);
    assert!(
        w.gitea.issue(9)["title"]
            .as_str()
            .unwrap()
            .contains("TypeError")
    );
    w.event("production", 3).await;
    w.drained().await;
    assert_eq!(w.gitea.calls("POST").len(), 1);

    // Closed there, it is resolved here; the error comes back and reopens it.
    w.gitea.edit(9, json!({"state": "closed"}));
    w.send(hook("issues", &issue_hook("closed", 9), &secret))
        .await;
    assert_eq!(w.first_issue().await.status, "resolved");
    w.event("production", 4).await;
    assert_eq!(w.first_issue().await.status, "unresolved");
    w.gitea.state(9, "open").await;
}

#[actix_web::test]
async fn an_issue_opened_with_its_answer_lost_is_found_not_opened_again() {
    let w = World::new().await;
    w.connect(json!({"auto_create_issues": true})).await;
    w.gitea.fault("POST", "/repos/acme/web/issues", Fault::Lose);
    w.event("production", 1).await;
    assert_eq!(w.opened().await["number"], 9);
    assert_eq!(w.gitea.forge().issues.len(), 3);
    let searched = w
        .gitea
        .calls("GET")
        .into_iter()
        .any(|c| c.path == "/repos/acme/web/issues" && c.query.contains_key("since"));
    assert!(searched);
}

#[actix_web::test]
async fn an_issue_refused_at_first_is_opened_by_a_later_attempt() {
    let w = World::new().await;
    w.connect(json!({"auto_create_issues": true})).await;
    w.gitea
        .fault("POST", "/repos/acme/web/issues", Fault::Refuse(503));
    w.event("production", 1).await;
    assert_eq!(w.opened().await["number"], 9);
    assert_eq!(w.gitea.forge().issues.len(), 3);
}
