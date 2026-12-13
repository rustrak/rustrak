//! Integrations: a plugin sends through integration settings
//! (`ctx.webhook("deploys")`, `ctx.slack("alerts")`...) where an admin picks
//! one of the integrations configured in Rustrak and where it sends, as an
//! alert rule's channel; or, declared apart, directly through the ones the
//! owner shares with it (`ctx.direct()`), naming where each message goes.
//! Rustrak sends as it sends alerts, with credentials the plugin never sees.

use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use actix_web::{App, HttpRequest, HttpResponse, HttpServer, web};
use hmac::{Hmac, KeyInit, Mac};
use rustrak::app::AppState;
use rustrak::config::SmtpSettings;
use rustrak::models::{CreateAlertIntegration, ProviderType, UserRole};
use rustrak::plugins::host::Source;
use rustrak::services::AlertService;
use serde_json::{Value, json};
use sha2::Sha256;

use crate::common::{self, TestDb, plugins::hello_rtp};

const SECRET: &str = "whsec-never-shown";

/// One request the receiver took.
#[derive(Clone, Debug)]
struct Received {
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl Received {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// An endpoint on loopback that records every request and answers `/fail`
/// with a 500 quoting its `x-api-key`, and anything else with a 200 and
/// `thanks`.
struct Receiver {
    url: String,
    got: Arc<Mutex<Vec<Received>>>,
}

impl Receiver {
    async fn start() -> Self {
        rustrak::services::notification::allow_private_destinations(true);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let got = Arc::new(Mutex::new(Vec::new()));
        let data = web::Data::from(got.clone());
        let server = HttpServer::new(move || {
            App::new()
                .app_data(data.clone())
                .default_service(web::to(record))
        })
        .workers(1)
        .listen(listener)
        .unwrap()
        .run();
        actix_web::rt::spawn(server);
        Self { url, got }
    }

    fn got(&self) -> Vec<Received> {
        self.got.lock().unwrap().clone()
    }
}

async fn record(
    req: HttpRequest,
    body: web::Bytes,
    got: web::Data<Mutex<Vec<Received>>>,
) -> HttpResponse {
    got.lock().unwrap().push(Received {
        path: req.path().to_string(),
        headers: req
            .headers()
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_str().unwrap_or_default().to_string()))
            .collect(),
        body: String::from_utf8_lossy(&body).into_owned(),
    });
    // An endpoint that quotes the request back, the key with it.
    let key = req
        .headers()
        .get("x-api-key")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    if req.path() == "/fail" {
        HttpResponse::InternalServerError().body(format!("upstream broke, key {key}"))
    } else if req.path() == "/json" {
        HttpResponse::Ok().json(json!({ "key": key }))
    } else {
        HttpResponse::Ok().body("thanks")
    }
}

struct Fixture {
    db: TestDb,
    state: AppState,
    project: i32,
    token: String,
}

/// `hello` installed and active in one project, with an owner's token.
async fn fixture() -> Fixture {
    fixture_with(common::config()).await
}

async fn fixture_with(config: rustrak::config::Config) -> Fixture {
    let db = TestDb::new().await;
    let state = common::state(&db.pool, config).await;
    let (project, _) = common::create_ingest_project(&db.pool, "web").await;
    state
        .plugins
        .install(&db.pool, hello_rtp(), Source::Upload)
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
    }
}

impl Fixture {
    /// An integration stored as the Integrations page stores it. Slack's
    /// URL is written directly: the page only takes https, and the test's
    /// Slack is on plain http.
    async fn integration(&self, provider_type: ProviderType, credentials: Value) -> i32 {
        if provider_type == ProviderType::Slack {
            return sqlx::query_scalar(
                "INSERT INTO alert_integrations (name, provider_type, credentials, is_enabled) \
                 VALUES ($1, 'slack', $2, true) RETURNING id",
            )
            .bind(format!("slack {}", uuid::Uuid::new_v4().simple()))
            .bind(&credentials)
            .fetch_one(&self.db.pool)
            .await
            .unwrap();
        }
        // An instance SMTP, so an email integration may leave its own out.
        let instance = SmtpSettings {
            host: Some("127.0.0.1".into()),
            ..SmtpSettings::default()
        };
        AlertService::create_channel(
            &self.db.pool,
            &instance,
            CreateAlertIntegration {
                name: format!("{provider_type} {}", uuid::Uuid::new_v4().simple()),
                provider_type,
                credentials,
                is_enabled: true,
            },
        )
        .await
        .unwrap()
        .id
    }

    /// Writes hello's instance settings through the API, as its form does.
    async fn set(&self, patch: Value) -> (u16, Value) {
        self.api(
            actix_web::test::TestRequest::put()
                .uri("/api/settings/plugins/hello/settings")
                .set_json(patch),
        )
        .await
    }

    /// Writes hello's settings in its project.
    async fn set_in_project(&self, patch: Value) -> (u16, Value) {
        self.api(
            actix_web::test::TestRequest::put()
                .uri(&format!(
                    "/api/projects/{}/plugin-settings/hello",
                    self.project
                ))
                .set_json(patch),
        )
        .await
    }

    /// Shares the integration `id` with hello, or stops sharing it.
    async fn share(&self, id: i32, shared: bool) -> (u16, Value) {
        let uri = format!("/api/settings/plugins/hello/integrations/{id}");
        self.api(if shared {
            actix_web::test::TestRequest::put().uri(&uri)
        } else {
            actix_web::test::TestRequest::delete().uri(&uri)
        })
        .await
    }

    async fn api(&self, req: actix_web::test::TestRequest) -> (u16, Value) {
        let app = common::app_with(&self.state).await;
        let req = req
            .insert_header(("Authorization", format!("Bearer {}", self.token)))
            .to_request();
        let resp = actix_web::test::call_service(&app, req).await;
        let status = resp.status().as_u16();
        let body = actix_web::test::read_body(resp).await;
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    /// Asks hello's `/integrations` route, in its project, to run `op`:
    /// its status and body, as the route got them from the host.
    async fn call(&self, op: Value) -> (u16, Value) {
        let app = common::app_with(&self.state).await;
        let req = actix_web::test::TestRequest::post()
            .uri(&format!(
                "/api/projects/{}/plugins/hello/integrations",
                self.project
            ))
            .insert_header(("Authorization", format!("Bearer {}", self.token)))
            .set_json(op)
            .to_request();
        let resp = actix_web::test::call_service(&app, req).await;
        let status = resp.status().as_u16();
        let body = actix_web::test::read_body(resp).await;
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }
}

fn signature(secret: &str, timestamp: &str, body: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(secret.as_bytes()).unwrap();
    mac.update(format!("{timestamp}.{body}").as_bytes());
    format!("sha256={}", hex::encode(mac.finalize().into_bytes()))
}

#[actix_web::test]
async fn a_plugin_sends_through_the_webhook_its_setting_names_signed_with_a_secret_it_never_sees() {
    let f = fixture().await;
    let receiver = Receiver::start().await;
    let id = f
        .integration(
            ProviderType::Webhook,
            json!({
                "url": format!("{}/hook", receiver.url),
                "secret": SECRET,
                "headers": { "x-team": "payments" },
            }),
        )
        .await;
    // Routed as an alert rule's channel: a URL and a header of its own.
    let deploys = json!({
        "integration_id": id,
        "routing_override": {
            "url": format!("{}/deploys", receiver.url),
            "extra_headers": { "x-env": "prod" },
        },
    });
    let (status, view) = f.set(json!({ "deploys": deploys })).await;
    assert_eq!(status, 200, "{view}");
    // The form reads it back, and no secret: header values are secrets.
    let routed = json!({
        "integration_id": id,
        "routing_override": { "url": format!("{}/deploys", receiver.url) },
    });
    assert_eq!(view["values"]["deploys"], routed);
    assert_eq!(view["resolved"]["deploys"], routed);
    assert!(!view.to_string().contains(SECRET));
    assert!(!view.to_string().contains("x-env"), "{view}");
    // Saving back what the form read keeps the headers it never saw, and so
    // does naming the integration with no routing at all.
    let (status, view) = f.set(json!({ "deploys": { "integration_id": id } })).await;
    assert_eq!(status, 200, "{view}");
    let (status, view) = f.set(json!({ "deploys": routed })).await;
    assert_eq!(status, 200, "{view}");

    let (status, answer) = f
        .call(json!({ "op": "webhook", "setting": "deploys", "body": { "deployed": "v2" } }))
        .await;

    assert_eq!(status, 200, "{answer}");
    assert_eq!(answer, json!({ "status": 200, "body": "thanks" }));
    let got = receiver.got();
    assert_eq!(got.len(), 1);
    let hook = &got[0];
    assert_eq!(hook.path, "/deploys");
    assert_eq!(
        serde_json::from_str::<Value>(&hook.body).unwrap(),
        json!({ "deployed": "v2" })
    );
    let timestamp = hook.header("x-rustrak-timestamp").expect("timestamp");
    assert_eq!(
        hook.header("x-rustrak-signature"),
        Some(signature(SECRET, timestamp, &hook.body).as_str())
    );
    assert_eq!(hook.header("x-team"), Some("payments"));
    assert_eq!(hook.header("x-env"), Some("prod"));
    assert_eq!(hook.header("x-rustrak-plugin"), Some("hello"));

    // Where it sends, and the headers it sends, are the host's: the plugin
    // reads its other settings, not this one.
    let (_, seen) = f.call(json!({ "op": "settings" })).await;
    assert_eq!(seen["greeting"], "Hello", "{seen}");
    assert!(seen.get("deploys").is_none(), "{seen}");
}

#[actix_web::test]
async fn a_setting_sends_nothing_until_set_and_only_as_the_kind_it_declares() {
    let f = fixture().await;
    let receiver = Receiver::start().await;
    let id = f
        .integration(
            ProviderType::Webhook,
            json!({ "url": format!("{}/hook", receiver.url) }),
        )
        .await;
    // Another setting's integration is not this one's.
    let slack = f
        .integration(
            ProviderType::Slack,
            json!({ "method": "webhook", "webhook_url": format!("{}/slack", receiver.url) }),
        )
        .await;
    let (status, body) = f
        .set(json!({ "alerts": { "integration_id": slack, "routing_override": {} } }))
        .await;
    assert_eq!(status, 200, "{body}");

    let (_, answer) = f
        .call(json!({ "op": "webhook", "setting": "deploys", "body": {} }))
        .await;
    assert_eq!(answer, json!({ "error": "NotSet" }));

    f.set(json!({ "deploys": { "integration_id": id, "routing_override": {} } }))
        .await;
    // A Slack setting, a text one and one never declared are not webhooks.
    for setting in ["alerts", "greeting", "elsewhere"] {
        let (_, answer) = f
            .call(json!({ "op": "webhook", "setting": setting, "body": {} }))
            .await;
        assert_eq!(answer, json!({ "error": "Forbidden" }), "{setting}");
    }
    assert!(receiver.got().is_empty());
}

#[actix_web::test]
async fn a_setting_takes_only_an_integration_of_its_kind_routed_as_it_can_send() {
    let f = fixture().await;
    let slack = f
        .integration(
            ProviderType::Slack,
            json!({ "method": "webhook", "webhook_url": "http://127.0.0.1:9/slack" }),
        )
        .await;
    let email = f.integration(ProviderType::Email, json!({})).await;

    for (patch, why) in [
        (
            json!({ "deploys": { "integration_id": slack, "routing_override": {} } }),
            "webhook",
        ),
        // An email needs who it goes to, as an alert rule's channel does.
        (
            json!({ "report": { "integration_id": email, "routing_override": {} } }),
            "recipient",
        ),
        (
            json!({ "deploys": { "integration_id": 9999, "routing_override": {} } }),
            "no integration",
        ),
        (
            json!({ "deploys": "https://example.com/hook" }),
            "integration",
        ),
    ] {
        let (status, body) = f.set(patch.clone()).await;
        assert_eq!(status, 400, "{patch}: {body}");
        assert!(body.to_string().contains(why), "{patch}: {body}");
    }

    let (_, view) = f
        .api(actix_web::test::TestRequest::get().uri("/api/settings/plugins/hello/settings"))
        .await;
    assert_eq!(view["values"].get("deploys"), None);
    assert_eq!(view["values"].get("report"), None);
}

#[actix_web::test]
async fn a_project_sends_through_its_own_integration_and_the_rest_through_the_instances() {
    let f = fixture().await;
    let receiver = Receiver::start().await;
    let slack = |path: &str| json!({ "method": "webhook", "webhook_url": format!("{}/{path}", receiver.url) });
    let everyone = f.integration(ProviderType::Slack, slack("everyone")).await;
    let web = f.integration(ProviderType::Slack, slack("web")).await;
    f.set(json!({ "alerts": { "integration_id": everyone, "routing_override": {} } }))
        .await;
    let post = || f.call(json!({ "op": "slack", "setting": "alerts", "text": "hi" }));

    post().await;
    let (status, body) = f
        .set_in_project(json!({ "alerts": { "integration_id": web, "routing_override": {} } }))
        .await;
    assert_eq!(status, 200, "{body}");
    post().await;
    // Back to the instance's.
    f.set_in_project(json!({ "alerts": null })).await;
    post().await;

    let paths: Vec<_> = receiver.got().into_iter().map(|r| r.path).collect();
    assert_eq!(paths, ["/everyone", "/web", "/everyone"]);
}

#[actix_web::test]
async fn a_cleared_setting_or_a_deleted_integration_sends_nothing_again() {
    let f = fixture().await;
    let receiver = Receiver::start().await;
    let webhook = json!({ "url": format!("{}/hook", receiver.url) });
    let id = f.integration(ProviderType::Webhook, webhook.clone()).await;
    f.set(json!({ "deploys": { "integration_id": id, "routing_override": {} } }))
        .await;

    f.set(json!({ "deploys": null })).await;
    let (_, answer) = f
        .call(json!({ "op": "webhook", "setting": "deploys", "body": {} }))
        .await;
    assert_eq!(answer, json!({ "error": "NotSet" }));

    let other = f.integration(ProviderType::Webhook, webhook).await;
    f.set(json!({ "deploys": { "integration_id": other, "routing_override": {} } }))
        .await;
    AlertService::delete_channel(&f.db.pool, other)
        .await
        .unwrap();
    let (_, answer) = f
        .call(json!({ "op": "webhook", "setting": "deploys", "body": {} }))
        .await;
    assert_eq!(answer, json!({ "error": "NotSet" }));

    // Set, then of another kind (a setting an update gave another kind).
    let third = f
        .integration(
            ProviderType::Webhook,
            json!({ "url": format!("{}/hook", receiver.url) }),
        )
        .await;
    f.set(json!({ "deploys": { "integration_id": third, "routing_override": {} } }))
        .await;
    sqlx::query("UPDATE alert_integrations SET provider_type = 'custom_webhook' WHERE id = $1")
        .bind(third)
        .execute(&f.db.pool)
        .await
        .unwrap();
    let (_, answer) = f
        .call(json!({ "op": "webhook", "setting": "deploys", "body": {} }))
        .await;
    assert_eq!(answer, json!({ "error": "NotSet" }));
    assert!(receiver.got().is_empty());
}

#[actix_web::test]
async fn a_turned_off_integration_sends_nothing() {
    let f = fixture().await;
    let receiver = Receiver::start().await;
    let id = f
        .integration(
            ProviderType::Webhook,
            json!({ "url": format!("{}/hook", receiver.url) }),
        )
        .await;
    f.set(json!({ "deploys": { "integration_id": id, "routing_override": {} } }))
        .await;
    sqlx::query("UPDATE alert_integrations SET is_enabled = false WHERE id = $1")
        .bind(id)
        .execute(&f.db.pool)
        .await
        .unwrap();

    let (_, answer) = f
        .call(json!({ "op": "webhook", "setting": "deploys", "body": {} }))
        .await;

    assert_eq!(answer, json!({ "error": "Disabled" }));
    assert!(receiver.got().is_empty());
}

#[actix_web::test]
async fn a_provider_that_refuses_answers_its_status_without_the_integrations_secrets() {
    let f = fixture().await;
    let receiver = Receiver::start().await;
    let id = f
        .integration(
            ProviderType::Webhook,
            json!({
                "url": format!("{}/fail", receiver.url),
                "headers": { "x-api-key": SECRET },
            }),
        )
        .await;
    f.set(json!({ "deploys": { "integration_id": id, "routing_override": {} } }))
        .await;

    let (_, answer) = f
        .call(json!({ "op": "webhook", "setting": "deploys", "body": {} }))
        .await;

    assert_eq!(
        answer,
        json!({ "error": "Provider { status: Some(500), message: \"HTTP 500: upstream broke, key ****\" }" })
    );

    // A key the setting's routing adds is as secret, quoted plain or as
    // JSON escapes it.
    let plain = f
        .integration(
            ProviderType::Webhook,
            json!({ "url": format!("{}/hook", receiver.url) }),
        )
        .await;
    for (path, key) in [("/fail", "routing-key-1"), ("/json", "rout\"ing-key-2")] {
        let (status, view) = f
            .set(json!({ "deploys": {
                "integration_id": plain,
                "routing_override": {
                    "url": format!("{}{path}", receiver.url),
                    "extra_headers": { "x-api-key": key },
                },
            } }))
            .await;
        assert_eq!(status, 200, "{view}");
        let (_, answer) = f
            .call(json!({ "op": "webhook", "setting": "deploys", "body": {} }))
            .await;
        let answer = answer.to_string();
        assert!(answer.contains("****"), "{answer}");
        assert!(!answer.contains("routing-key"), "{answer}");
    }
}

#[actix_web::test]
async fn a_plugin_posts_to_slack_through_the_integration_its_setting_names() {
    let f = fixture().await;
    let receiver = Receiver::start().await;
    let id = f
        .integration(
            ProviderType::Slack,
            json!({ "method": "webhook", "webhook_url": format!("{}/services/T0/B0/x", receiver.url) }),
        )
        .await;
    f.set(json!({ "alerts": { "integration_id": id, "routing_override": {} } }))
        .await;

    let (_, answer) = f
        .call(json!({ "op": "slack", "setting": "alerts", "text": "Deploy v2 is out" }))
        .await;

    assert_eq!(answer, json!({}));
    let got = receiver.got();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].path, "/services/T0/B0/x");
    assert_eq!(
        serde_json::from_str::<Value>(&got[0].body).unwrap(),
        json!({ "text": "Deploy v2 is out" })
    );
}

#[actix_web::test]
async fn a_custom_webhook_renders_its_own_template_with_the_plugins_context() {
    let f = fixture().await;
    let receiver = Receiver::start().await;
    let id = f
        .integration(
            ProviderType::CustomWebhook,
            json!({
                "url": format!("{}/bot", receiver.url),
                "secret": SECRET,
                "template": r#"{"msgtype": "text", "text": {"content": "{{ issue.title }} in {{ project }}"}}"#,
            }),
        )
        .await;
    f.set(json!({ "bot": { "integration_id": id, "routing_override": {} } }))
        .await;

    let (_, answer) = f
        .call(json!({
            "op": "custom-webhook",
            "setting": "bot",
            "body": { "issue": { "title": "TypeError \"x\"" }, "project": "web" },
        }))
        .await;

    assert_eq!(answer, json!({ "status": 200, "body": "thanks" }));
    let got = receiver.got();
    assert_eq!(got.len(), 1);
    assert_eq!(
        serde_json::from_str::<Value>(&got[0].body).unwrap(),
        json!({ "msgtype": "text", "text": { "content": "TypeError \"x\" in web" } })
    );
    let timestamp = got[0].header("x-rustrak-timestamp").unwrap();
    assert_eq!(
        got[0].header("x-rustrak-signature"),
        Some(signature(SECRET, timestamp, &got[0].body).as_str())
    );
    assert_eq!(got[0].header("x-rustrak-plugin"), Some("hello"));

    let (_, answer) = f
        .call(json!({ "op": "custom-webhook", "setting": "bot", "body": ["not", "an object"] }))
        .await;
    assert_eq!(
        answer,
        json!({ "error": "Invalid(\"the context is not a JSON object\")" })
    );
    assert_eq!(receiver.got().len(), 1);
}

/// A plain SMTP server on loopback that accepts every message: who each
/// was for, and its text, in order.
async fn smtp_server() -> (u16, Arc<Mutex<Vec<(String, String)>>>) {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let accepted = Arc::new(Mutex::new(Vec::new()));
    let log = accepted.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let log = log.clone();
            tokio::spawn(async move {
                let (read, mut write) = socket.into_split();
                let mut lines = BufReader::new(read).lines();
                let _ = write.write_all(b"220 localhost ESMTP\r\n").await;
                let (mut to, mut data, mut in_data) = (String::new(), String::new(), false);
                while let Ok(Some(line)) = lines.next_line().await {
                    let command = line.to_ascii_uppercase();
                    let answer = if in_data {
                        if line != "." {
                            data.push_str(&line);
                            data.push('\n');
                            continue;
                        }
                        in_data = false;
                        log.lock()
                            .unwrap()
                            .push((std::mem::take(&mut to), std::mem::take(&mut data)));
                        "250 queued"
                    } else if command.starts_with("RCPT TO:") {
                        to = line["RCPT TO:".len()..]
                            .trim_matches(|c| c == '<' || c == '>' || c == ' ')
                            .to_string();
                        "250 ok"
                    } else if command.starts_with("DATA") {
                        in_data = true;
                        "354 go ahead"
                    } else if command.starts_with("QUIT") {
                        let _ = write.write_all(b"221 bye\r\n").await;
                        break;
                    } else {
                        "250 ok"
                    };
                    if write
                        .write_all(format!("{answer}\r\n").as_bytes())
                        .await
                        .is_err()
                    {
                        break;
                    }
                }
            });
        }
    });
    (port, accepted)
}

/// hello with the instance's SMTP on a loopback server: what it accepted.
async fn with_smtp() -> (Fixture, Arc<Mutex<Vec<(String, String)>>>) {
    let (port, accepted) = smtp_server().await;
    let f = fixture_with(rustrak::config::Config {
        smtp: SmtpSettings {
            host: Some("127.0.0.1".into()),
            port,
            tls: Some(rustrak::config::SmtpTls::None),
            ..SmtpSettings::default()
        },
        ..common::config()
    })
    .await;
    (f, accepted)
}

#[actix_web::test]
async fn a_plugin_emails_the_recipients_its_setting_names_and_says_it_sent_it() {
    let (f, accepted) = with_smtp().await;
    // No server of its own: the instance's.
    let id = f.integration(ProviderType::Email, json!({})).await;
    let (status, body) = f
        .set(json!({ "report": {
            "integration_id": id,
            "routing_override": { "recipients": ["oncall@example.com", "lead@example.org"] },
        } }))
        .await;
    assert_eq!(status, 200, "{body}");

    let (_, answer) = f
        .call(json!({ "op": "email", "setting": "report", "text": "The nightly import failed." }))
        .await;

    assert_eq!(answer, json!({}));
    let got = accepted.lock().unwrap().clone();
    assert_eq!(
        got.iter().map(|(to, _)| to.as_str()).collect::<Vec<_>>(),
        ["oncall@example.com", "lead@example.org"]
    );
    let text = &got[0].1;
    assert!(text.contains("Subject: From hello"), "{text}");
    assert!(text.contains("X-Rustrak-Plugin: hello"), "{text}");
    assert!(text.contains("The nightly import failed."), "{text}");
}

#[actix_web::test]
async fn a_package_that_sends_through_a_kind_it_neither_sets_nor_sends_directly_is_refused() {
    let db = TestDb::new().await;
    let state = common::state(&db.pool, common::config()).await;
    // Its webhook setting turned into a Slack one: the code still sends webhooks.
    let undeclared =
        common::plugins::hello_rtp_with(|m| m.replace(r#"kind = "webhook""#, r#"kind = "slack""#));

    let refused = state
        .plugins
        .install(&db.pool, undeclared, Source::Upload)
        .await
        .err()
        .expect("refused");

    assert!(
        refused
            .to_string()
            .contains("sends through webhook integrations"),
        "{refused}"
    );
    assert!(state.plugins.get("hello").is_none());
}

#[actix_web::test]
async fn sending_directly_reaches_only_the_integrations_the_owner_shares() {
    let (f, accepted) = with_smtp().await;
    let receiver = Receiver::start().await;
    let email = f.integration(ProviderType::Email, json!({})).await;
    let hook = f
        .integration(
            ProviderType::Webhook,
            json!({ "url": format!("{}/hook", receiver.url), "secret": SECRET }),
        )
        .await;
    let not_shared = f
        .integration(
            ProviderType::Webhook,
            json!({ "url": format!("{}/other", receiver.url) }),
        )
        .await;
    let direct = |op: Value| f.call(op);

    let (_, answer) = direct(json!({ "op": "direct-list" })).await;
    assert_eq!(answer, json!([]));
    for id in [email, hook] {
        let (status, body) = f.share(id, true).await;
        assert_eq!(status, 200, "{body}");
    }

    // Shared before an update dropped its kind: not listed.
    let slack = f
        .integration(
            ProviderType::Slack,
            json!({ "method": "webhook", "webhook_url": format!("{}/slack", receiver.url) }),
        )
        .await;
    sqlx::query("INSERT INTO plugin_integrations (plugin_id, integration_id) VALUES ('hello', $1)")
        .bind(slack)
        .execute(&f.db.pool)
        .await
        .unwrap();

    let (_, answer) = direct(json!({ "op": "direct-list" })).await;
    let listed: Vec<_> = answer
        .as_array()
        .unwrap()
        .iter()
        .map(|i| (i["id"].as_i64().unwrap() as i32, i["kind"].clone()))
        .collect();
    assert_eq!(listed, [(email, json!("email")), (hook, json!("webhook"))]);
    assert!(!answer.to_string().contains(SECRET));

    // Who it goes to is the plugin's.
    let (_, answer) = direct(json!({
        "op": "direct-email", "id": email, "to": ["anyone@example.net"], "text": "Hi",
    }))
    .await;
    assert_eq!(answer, json!({}));
    assert_eq!(accepted.lock().unwrap()[0].0, "anyone@example.net");
    let (_, answer) =
        direct(json!({ "op": "direct-webhook", "id": hook, "body": { "a": 1 } })).await;
    assert_eq!(answer, json!({ "status": 200, "body": "thanks" }));
    assert_eq!(receiver.got()[0].path, "/hook");
    assert_eq!(receiver.got()[0].header("x-rustrak-plugin"), Some("hello"));

    // Not shared, an id of another kind, or no longer shared.
    for op in [
        json!({ "op": "direct-webhook", "id": not_shared, "body": {} }),
        json!({ "op": "direct-email", "id": hook, "to": ["a@example.com"], "text": "Hi" }),
    ] {
        let (_, answer) = direct(op.clone()).await;
        assert_eq!(answer, json!({ "error": "Forbidden" }), "{op}");
    }
    f.share(hook, false).await;
    let (_, answer) = direct(json!({ "op": "direct-webhook", "id": hook, "body": {} })).await;
    assert_eq!(answer, json!({ "error": "Forbidden" }));
    let (_, answer) =
        direct(json!({ "op": "direct-email", "id": email, "to": [], "text": "Hi" })).await;
    assert!(
        answer["error"].as_str().unwrap().starts_with("Invalid"),
        "{answer}"
    );
    assert_eq!(receiver.got().len(), 1);
}

#[actix_web::test]
async fn an_owner_shares_only_integrations_of_the_kinds_the_plugin_sends_directly() {
    let f = fixture().await;
    let slack = f
        .integration(
            ProviderType::Slack,
            json!({ "method": "webhook", "webhook_url": "http://127.0.0.1:9/slack" }),
        )
        .await;
    let hook = f
        .integration(
            ProviderType::Webhook,
            json!({ "url": "http://127.0.0.1:9/hook" }),
        )
        .await;

    let (status, body) = f.share(slack, true).await;
    assert_eq!(status, 400, "{body}");
    let (status, _) = f.share(9999, true).await;
    assert_eq!(status, 404);
    let (status, summary) = f.share(hook, true).await;
    assert_eq!(status, 200);

    assert_eq!(summary["directIntegrations"], json!(["email", "webhook"]));
    assert_eq!(summary["sharedIntegrations"], json!([hook]));
    assert_eq!(summary["github"], json!(true));
    // Deleting it stops sharing it.
    AlertService::delete_channel(&f.db.pool, hook)
        .await
        .unwrap();
    let summary = f.state.plugins.summary(&f.db.pool, "hello").await.unwrap();
    assert!(summary.shared_integrations.is_empty());
}

#[actix_web::test]
async fn sending_a_projects_webhook_elsewhere_takes_changing_integrations() {
    use rustrak::models::Permission;
    use rustrak::models::rbac::{Action, Resource};
    use rustrak::services::RoleService;

    let f = fixture().await;
    let id = f
        .integration(
            ProviderType::Webhook,
            json!({ "url": "https://hooks.example.com/in", "headers": { "authorization": SECRET } }),
        )
        .await;
    let editor = common::seed_user(&f.db.pool, "editor@example.com", UserRole::Member).await;
    let role = RoleService::create(
        &f.db.pool,
        "project editor",
        "",
        vec![Permission {
            resource: Resource::Project,
            action: Action::Update,
        }],
        vec![],
    )
    .await
    .unwrap()
    .id;
    RoleService::assign(&f.db.pool, editor.id, role, Some(f.project))
        .await
        .unwrap();
    let as_editor = Fixture {
        token: common::token_for(&f.db.pool, editor.id).await,
        ..f
    };
    let set = |url: &str| json!({ "deploys": { "integration_id": id, "routing_override": { "url": url } } });

    // The integration's own address is no redirect; another one would carry
    // its headers there.
    let (status, body) = as_editor
        .set_in_project(set("https://hooks.example.com/in"))
        .await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = as_editor
        .set_in_project(set("https://attacker.example.net/"))
        .await;
    assert_eq!(status, 403, "{body}");
    let (status, body) = as_editor
        .set_in_project(json!({ "deploys": { "integration_id": id, "routing_override": {} } }))
        .await;
    assert_eq!(status, 200, "{body}");
}
