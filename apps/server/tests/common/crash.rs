//! Crash tests against the real binary: start it with a failpoint, drive
//! envelopes until it aborts, restart it without one, and check that every
//! acknowledged event was stored exactly once.
//!
//! `failpoint!` is compiled into the binary these tests spawn by the
//! `test-seams` feature every test build has.

use std::collections::HashSet;
use std::net::TcpListener;
use std::os::unix::process::ExitStatusExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rustrak::config::DatabaseConfig;
use rustrak::models::AlertType;
use tempfile::TempDir;

/// Envelopes are sent `AT_ONCE` at a time with a pause between, so the digest
/// forms batches of more than one event, until the server dies. The failpoint
/// fires on its `hit`th pass, so some events are digested before the crash
/// and some are only acknowledged. A fixed count raced the digest: on a slow
/// runner its `hit`th batch came after the last send, and the crash landed
/// after the run instead of inside it. `MAX_ENVELOPES` only bounds a server
/// that never reaches its failpoint.
const MAX_ENVELOPES: usize = 400;
const AT_ONCE: usize = 8;

/// The pass a failpoint fires on: an ingest one passes once per event, a
/// digest one once per batch, an alert one once per resolution.
fn hit(failpoint: &str) -> u32 {
    if failpoint.starts_with("gitlab.") {
        return 1;
    }
    if failpoint.starts_with("digest.") || failpoint.starts_with("alerts.") {
        2
    } else {
        10
    }
}

/// One server process on a temp database and spool.
struct Server {
    child: Child,
    port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A port no other crash test in this process was given. The listener is
/// dropped before the server binds, so the OS can hand the same port to a
/// test running in parallel; that server would then answer this one's
/// `/health` while this one dies with `AddrInUse`.
pub fn free_port() -> u16 {
    static GIVEN: std::sync::Mutex<Vec<u16>> = std::sync::Mutex::new(Vec::new());
    let mut given = GIVEN.lock().unwrap();
    loop {
        let port = TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .expect("free port")
            .port();
        if !given.contains(&port) {
            given.push(port);
            return port;
        }
    }
}

fn database_url(dir: &Path) -> String {
    format!("sqlite://{}?mode=rwc", dir.join("rustrak.db").display())
}

fn spawn(dir: &Path, failpoint: Option<&str>) -> Server {
    let port = free_port();
    let log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("server.log"))
        .expect("server log");
    let mut command = Command::new(env!("CARGO_BIN_EXE_rustrak"));
    command
        // No `.env` from the source tree: dotenvy reads the working directory.
        .current_dir(dir)
        .env("DATABASE_URL", database_url(dir))
        .env("INGEST_DIR", dir.join("ingest"))
        .env("RUSTRAK_PLUGINS_DIR", dir.join("plugins"))
        .env("HOST", "127.0.0.1")
        .env("PORT", port.to_string())
        .env("RUSTRAK_TELEMETRY", "false")
        .env("RUSTRAK_DASHBOARD", "off")
        .env("RUST_LOG", "warn")
        // The alert case's webhook listens on loopback.
        .env("RUSTRAK_ALERTS_ALLOW_PRIVATE_NETWORKS", "true")
        .env_remove("RUSTRAK_FAILPOINT")
        .stdout(Stdio::null())
        .stderr(log);
    if let Some(name) = failpoint {
        command
            .env("RUSTRAK_FAILPOINT", name)
            .env("RUSTRAK_FAILPOINT_HIT", hit(name).to_string());
    }
    Server {
        child: command.spawn().expect("spawn the server binary"),
        port,
    }
}

async fn wait_healthy(server: &mut Server, client: &reqwest::Client, dir: &Path) {
    let deadline = Instant::now() + Duration::from_secs(30);
    let url = format!("http://127.0.0.1:{}/health", server.port);
    loop {
        if let Ok(Some(status)) = server.child.try_wait() {
            panic!(
                "server exited before it was ready ({status}):\n{}",
                log_tail(dir)
            );
        }
        if client
            .get(&url)
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "server not ready:\n{}",
            log_tail(dir)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The failpoint aborts: SIGABRT, not a clean exit.
async fn wait_abort(server: &mut Server, failpoint: &str, dir: &Path) {
    let deadline = Instant::now() + Duration::from_secs(15);
    let status = loop {
        if let Some(status) = server.child.try_wait().expect("wait") {
            break status;
        }
        assert!(
            Instant::now() < deadline,
            "server never hit failpoint {failpoint}:\n{}",
            log_tail(dir)
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert_eq!(
        status.signal(),
        Some(libc::SIGABRT),
        "expected an abort at {failpoint}, got {status}:\n{}",
        log_tail(dir)
    );
}

fn log_tail(dir: &Path) -> String {
    let log = std::fs::read_to_string(dir.join("server.log")).unwrap_or_default();
    let lines: Vec<_> = log.lines().collect();
    lines[lines.len().saturating_sub(30)..].join("\n")
}

async fn open_pool(dir: &Path) -> rustrak::db::DbPool {
    rustrak::db::create_pool(&DatabaseConfig {
        url: database_url(dir),
        ..DatabaseConfig::default()
    })
    .await
    .expect("pool")
}

/// The project the envelopes go to, created before the server first starts.
async fn create_project(dir: &Path) -> (i32, String) {
    let pool = open_pool(dir).await;
    rustrak::db::run_migrations(&pool)
        .await
        .expect("migrations");
    let project = super::create_ingest_project(&pool, "crash").await;
    pool.close().await;
    project
}

async fn stored_event_ids(dir: &Path) -> Vec<String> {
    let pool = open_pool(dir).await;
    let ids: Vec<uuid::Uuid> = sqlx::query_scalar("SELECT event_id FROM events")
        .fetch_all(&pool)
        .await
        .expect("events");
    pool.close().await;
    ids.into_iter().map(|id| id.simple().to_string()).collect()
}

fn pending_files(dir: &Path) -> usize {
    std::fs::read_dir(dir.join("ingest")).map_or(0, |entries| {
        entries
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".pending.json"))
            .count()
    })
}

fn dead_letters(dir: &Path) -> usize {
    std::fs::read_dir(dir.join("ingest").join("dead")).map_or(0, |entries| entries.count())
}

/// A webhook receiver on loopback: answers 200 to every POST and keeps
/// each body it got.
fn webhook_listener() -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = TcpListener::bind("127.0.0.1:0").expect("webhook listener");
    let url = format!("http://{}/hook", listener.local_addr().unwrap());
    let bodies = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let kept = std::sync::Arc::clone(&bodies);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream);
            let mut length = 0;
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap_or(0) == 0 || line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse().unwrap_or(0);
                }
            }
            let mut body = vec![0; length];
            if reader.read_exact(&mut body).is_ok() {
                kept.lock()
                    .unwrap()
                    .push(String::from_utf8_lossy(&body).into_owned());
            }
            let _ = reader
                .into_inner()
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
        }
    });
    (url, bodies)
}

/// A rule on the project that posts to `url`.
async fn add_rule(dir: &Path, project_id: i32, url: &str, alert_type: AlertType) {
    use rustrak::models::{
        AlertRuleChannelInput, CreateAlertIntegration, CreateAlertRule, ProviderType,
    };
    use rustrak::services::AlertService;
    let pool = open_pool(dir).await;
    let smtp = rustrak::config::SmtpSettings::default();
    let channel = AlertService::create_channel(
        &pool,
        &smtp,
        CreateAlertIntegration {
            name: "crash hook".to_string(),
            provider_type: ProviderType::Webhook,
            credentials: serde_json::json!({ "url": url }),
            is_enabled: true,
        },
    )
    .await
    .expect("integration");
    AlertService::create_rule(
        &pool,
        project_id,
        CreateAlertRule {
            name: "crash rule".to_string(),
            alert_types: vec![alert_type],
            channels: vec![AlertRuleChannelInput {
                integration_id: channel.id,
                routing_override: serde_json::json!({}),
            }],
            conditions: serde_json::json!({}),
            cooldown_minutes: 0,
        },
    )
    .await
    .expect("rule");
    pool.close().await;
}

async fn count(dir: &Path, sql: &'static str) -> i64 {
    let pool = open_pool(dir).await;
    let n = sqlx::query_scalar(sql)
        .fetch_one(&pool)
        .await
        .expect("count");
    pool.close().await;
    n
}

/// Runs the whole crash cycle at `failpoint` and asserts the guarantee: every
/// event that got a 200 is in `events` exactly once after the restart, the
/// spool drained, and nothing was dead-lettered.
pub async fn assert_acked_events_survive(failpoint: &str) {
    crash_cycle(failpoint, false, false).await;
}

/// [`assert_acked_events_survive`] with a new-issue alert rule posting to a
/// webhook: after the restart each issue has its one alert row, and no
/// alert was delivered twice.
pub async fn assert_alerts_survive(failpoint: &str) {
    let (temp, bodies) = crash_cycle(failpoint, true, false).await;
    let issues = count(temp.path(), "SELECT COUNT(*) FROM issues").await;
    let rows = count(temp.path(), "SELECT COUNT(*) FROM alert_history").await;
    assert!(issues > 0);
    assert_eq!(rows, issues, "one new-issue alert per issue");
    let bodies = bodies.lock().unwrap().clone();
    let unique: HashSet<_> = bodies.iter().collect();
    assert_eq!(unique.len(), bodies.len(), "an alert was delivered twice");
    assert!(bodies.len() as i64 <= rows);
}

/// Three issues are resolved and the server dies at `failpoint` on the second:
/// one alerted and done, one alerted but still queued, one not reached. After
/// the restart each has its one alert and none was delivered twice.
pub async fn assert_resolved_alerts_survive(failpoint: &str) {
    const ISSUES: i64 = 3;
    const QUEUED: &str = "SELECT COUNT(*) FROM issue_resolutions_to_alert";
    const ALERTS: &str = "SELECT COUNT(*) FROM alert_history";
    let temp = TempDir::new().expect("temp dir");
    let dir = temp.path();
    let (project_id, _) = create_project(dir).await;
    let (hook, bodies) = webhook_listener();
    add_rule(dir, project_id, &hook, AlertType::Resolved).await;
    let pool = open_pool(dir).await;
    for order in 1..=ISSUES {
        sqlx::query(
            "INSERT INTO issues (id, project_id, digest_order, first_seen, last_seen) \
             VALUES ($1, $2, $3, $4, $4)",
        )
        .bind(uuid::Uuid::new_v4())
        .bind(project_id)
        .bind(order)
        .bind(chrono::Utc::now())
        .execute(&pool)
        .await
        .expect("issue");
    }
    sqlx::query("UPDATE issues SET status = 'resolved'")
        .execute(&pool)
        .await
        .expect("resolve");
    pool.close().await;

    // The worker runs as soon as the server is up: it may die before it ever
    // answers `/health`.
    let mut server = spawn(dir, Some(failpoint));
    wait_abort(&mut server, failpoint, dir).await;
    drop(server);
    assert_eq!(count(dir, QUEUED).await, 2, "one done, two still queued");
    assert_eq!(count(dir, ALERTS).await, 2, "the third was not reached");

    let mut server = spawn(dir, None);
    wait_healthy(&mut server, &reqwest::Client::new(), dir).await;
    let deadline = Instant::now() + Duration::from_secs(30);
    while count(dir, QUEUED).await > 0 {
        assert!(
            Instant::now() < deadline,
            "resolutions still queued after the restart:\n{}",
            log_tail(dir)
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    drop(server);
    assert_eq!(count(dir, ALERTS).await, ISSUES, "one alert per resolution");
    let bodies = bodies.lock().unwrap().clone();
    let unique: HashSet<_> = bodies.iter().collect();
    assert_eq!(unique.len(), bodies.len(), "an alert was delivered twice");
}

/// [`assert_acked_events_survive`] with `hello` subscribed to new issues:
/// after the restart each issue was queued for it once and it received each
/// once.
pub async fn assert_plugin_events_survive(failpoint: &str) {
    let (temp, _) = crash_cycle(failpoint, false, true).await;
    let dir = temp.path();
    let issues = count(dir, "SELECT COUNT(*) FROM issues").await;
    assert!(issues > 0);
    let queued = count(
        dir,
        "SELECT COUNT(*) FROM plugin_deliveries WHERE kind = 'issue.created'",
    )
    .await;
    assert_eq!(queued, issues, "one issue.created per issue");
    let plugin = rusqlite::Connection::open(dir.join("plugins/hello/data.sqlite")).unwrap();
    let (received, deliveries): (i64, i64) = plugin
        .query_row(
            "SELECT COUNT(*), COALESCE(SUM(deliveries), 0) FROM received \
             WHERE kind = 'issue.created'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(received, issues, "the plugin received each new issue");
    // At least once: a delivery the crash cut short runs again.
    assert!(
        deliveries >= issues,
        "{deliveries} deliveries for {issues} issues"
    );
}

/// `hello`, installed and active in every project, as the server finds it
/// at start.
async fn install_hello(dir: &Path) {
    let pool = open_pool(dir).await;
    let host = rustrak::plugins::host::PluginHost::new(
        dir.join("plugins"),
        "http://127.0.0.1".to_string(),
    );
    host.install(
        &pool,
        super::plugins::hello_rtp(),
        rustrak::plugins::host::Source::Upload,
    )
    .await
    .expect("install hello");
    host.set_projects(&pool, "hello", true, None)
        .await
        .expect("hello everywhere");
    pool.close().await;
}

async fn crash_cycle(
    failpoint: &str,
    alerts: bool,
    plugin: bool,
) -> (TempDir, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
    let temp = TempDir::new().expect("temp dir");
    let dir = temp.path();
    let (project_id, key) = create_project(dir).await;
    let (hook, bodies) = webhook_listener();
    if alerts {
        add_rule(dir, project_id, &hook, AlertType::NewIssue).await;
    }
    if plugin {
        install_hello(dir).await;
    }
    let client = reqwest::Client::new();

    let mut server = spawn(dir, Some(failpoint));
    wait_healthy(&mut server, &client, dir).await;
    let url = format!(
        "http://127.0.0.1:{}/api/{project_id}/envelope/",
        server.port
    );

    let mut acked = HashSet::new();
    for group in 0..MAX_ENVELOPES / AT_ONCE {
        if server.child.try_wait().ok().flatten().is_some() {
            break;
        }
        let sends = (0..AT_ONCE).map(|i| {
            let (client, url, key) = (&client, &url, &key);
            async move {
                let id = uuid::Uuid::new_v4().simple().to_string();
                let event = super::EventBuilder::new()
                    .with_event_id(&id)
                    .with_exception("CrashTest", &format!("crash test {}", (group + i) % 3))
                    .build();
                let body = super::create_envelope(project_id as u32, key, &event);
                let sent = client
                    .post(url)
                    .header("X-Sentry-Auth", format!("Sentry sentry_key={key}"))
                    .body(body)
                    .send()
                    .await;
                sent.is_ok_and(|r| r.status().is_success()).then_some(id)
            }
        });
        acked.extend(
            futures_util::future::join_all(sends)
                .await
                .into_iter()
                .flatten(),
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // Already dead when sending stopped: the crash landed inside the run, even
    // during its last batch. Alive means the cap ran out first.
    let mid_run = server.child.try_wait().ok().flatten().is_some();

    wait_abort(&mut server, failpoint, dir).await;
    assert!(
        !acked.is_empty() && mid_run,
        "the crash should land mid-run: {} acknowledged, down when sending stopped: {mid_run}",
        acked.len()
    );
    drop(server);

    // Restart clean and let recovery drain the spool.
    let mut server = spawn(dir, None);
    wait_healthy(&mut server, &client, dir).await;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        // The spool first: an event is queued for its plugins before its
        // file goes, so a count read after it sees that delivery.
        let drained = pending_files(dir) == 0;
        let stored: HashSet<_> = stored_event_ids(dir).await.into_iter().collect();
        let delivering = plugin
            && count(
                dir,
                "SELECT COUNT(*) FROM plugin_deliveries WHERE done_at IS NULL",
            )
            .await
                > 0;
        if drained && acked.is_subset(&stored) && !delivering {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "after restart: {} acknowledged events missing, {} spool files left:\n{}",
            acked.difference(&stored).count(),
            pending_files(dir),
            log_tail(dir)
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    drop(server);

    let stored = stored_event_ids(dir).await;
    let unique: HashSet<_> = stored.iter().cloned().collect();
    assert_eq!(stored.len(), unique.len(), "an event was stored twice");
    let missing: Vec<_> = acked.difference(&unique).collect();
    assert!(missing.is_empty(), "acknowledged but lost: {missing:?}");
    assert_eq!(dead_letters(dir), 0, "events were dead-lettered");
    (temp, bodies)
}

/// Kill the real server between storing a change and its first write to
/// GitLab: a signed hook to relay or, with `linking`, a new link's comment.
/// Startup alone must deliver it once, without a redelivery or a second link.
pub async fn assert_gitlab_write_survives(failpoint: &str, linking: bool) {
    use actix_web::{App, HttpServer, web};
    use base64::{Engine as _, engine::general_purpose::STANDARD};
    use hmac::{Hmac, KeyInit, Mac};
    use rustrak::{models::CreateAuthToken, services::AuthTokenService};
    use serde_json::json;
    use sha2::Sha256;
    use std::sync::{Arc, Mutex};

    let temp = TempDir::new().unwrap();
    let dir = temp.path();
    let (project, _) = create_project(dir).await;
    let pool = open_pool(dir).await;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    type Writes = Mutex<Vec<(i64, serde_json::Value)>>;
    let writes = Arc::new(Writes::default());
    let received = web::Data::from(writes.clone());
    async fn record(
        calls: web::Data<Writes>,
        iid: web::Path<i64>,
        body: web::Json<serde_json::Value>,
    ) -> web::Json<serde_json::Value> {
        calls
            .lock()
            .unwrap()
            .push((iid.into_inner(), body.into_inner()));
        web::Json(json!({}))
    }
    let fake = HttpServer::new(move || {
        App::new()
            .app_data(received.clone())
            .route(
                "/api/v4/projects/42/issues/9",
                web::get().to(|| async {
                    web::Json(json!({"id":9003,"iid":9,"project_id":42,"title":"New","state":"opened","confidential":false}))
                }),
            )
            .route(
                "/api/v4/projects/42/issues/{iid}/notes",
                web::get().to(|| async { web::Json(json!([])) }),
            )
            .route(
                "/api/v4/projects/42/issues/{iid}/notes",
                web::post().to(record),
            )
            .route(
                "/api/v4/projects/42/issues/{iid}",
                web::put().to(record),
            )
    })
    .workers(1)
    .listen(listener)
    .unwrap()
    .run();
    actix_web::rt::spawn(fake);

    let id = uuid::Uuid::new_v4();
    sqlx::query(
        "INSERT INTO issues(id,project_id,digest_order,first_seen,last_seen) VALUES($1,$2,1,$3,$3)",
    )
    .bind(id)
    .bind(project)
    .bind(chrono::Utc::now())
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO gitlab_connection(id,generation,version,web_url,access_token,bot_id,username)
        VALUES(1,'one','one',$1,'fixture',10,'bot')",
    )
    .bind(url)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO gitlab_projects(gitlab_project_id,generation,signing_token) VALUES(42,'one',$1)")
        .bind(format!("whsec_{}",STANDARD.encode([1;32]))).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO gitlab_repositories(project_id,gitlab_project_id,binding,bound_at,
        repo_full_name,default_branch,code_mappings,auto_create_issues,auto_create_conditions,issue_template)
        VALUES($1,42,'active',0,'team/web','main','[]',false,'{}','{}')")
        .bind(project).execute(&pool).await.unwrap();
    for number in [7, 8] {
        sqlx::query("INSERT INTO gitlab_links(binding,issue_id,repo_full_name,number,title,url,state,created_at)
            VALUES('active',$1,'team/web',$2,'test','url','open',$3)")
            .bind(id).bind(number).bind(chrono::Utc::now()).execute(&pool).await.unwrap();
    }
    let token = AuthTokenService::create(&pool, CreateAuthToken::default())
        .await
        .unwrap()
        .token;
    pool.close().await;
    let client = reqwest::Client::new();
    let mut server = spawn(dir, Some(failpoint));
    wait_healthy(&mut server, &client, dir).await;
    let base = format!("http://127.0.0.1:{}/api", server.port);
    let now = chrono::Utc::now();
    let body = json!({"object_kind":"issue","project":{"id":42},"user":{"id":20},
        "object_attributes":{"project_id":42,"id":9001,"iid":7,"action":"close","state":"closed",
        "updated_at":now.to_rfc3339(),"confidential":false}})
    .to_string();
    let mut mac = Hmac::<Sha256>::new_from_slice(&[1; 32]).unwrap();
    mac.update(format!("crash.{}.{body}", now.timestamp()).as_bytes());
    let hook = client
        .post(format!("{base}/gitlab/webhook"))
        .header("webhook-id", "crash")
        .header("webhook-timestamp", now.timestamp().to_string())
        .header(
            "webhook-signature",
            format!("v1,{}", STANDARD.encode(mac.finalize().into_bytes())),
        )
        .header("X-Gitlab-Event", "Issue Hook")
        .body(body);
    let link = client
        .post(format!(
            "{base}/projects/{project}/issues/{id}/gitlab/links"
        ))
        .bearer_auth(token)
        .json(&json!({"reference":"9"}));
    let response = if linking { link } else { hook }.send().await;
    assert!(response.is_err(), "{response:?}");
    wait_abort(&mut server, failpoint, dir).await;
    drop(server);
    const QUEUED: &str = "SELECT COUNT(*) FROM repository_outbox";
    assert_eq!(count(dir, QUEUED).await, 1);
    assert!(writes.lock().unwrap().is_empty());
    let mut server = spawn(dir, None);
    wait_healthy(&mut server, &client, dir).await;
    super::eventually(|| async { (count(dir, QUEUED).await == 0).then_some(()) }).await;
    let writes = writes.lock().unwrap();
    if linking {
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].0, 9);
        let note = writes[0].1["body"].as_str().unwrap();
        assert!(note.starts_with("Linked to Rustrak issue"), "{note}");
    } else {
        assert_eq!(*writes, [(8, json!({"state_event":"close"}))]);
    }
}
