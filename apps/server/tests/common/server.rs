//! A real server on a free port, for the end-to-end tests that send what
//! an SDK sends over HTTP.

use actix_web::HttpServer;
use rustrak::config::Config;
use rustrak::db::DbPool;
use std::net::TcpListener;
use std::sync::Arc;
use tempfile::TempDir;
use tokio::sync::Notify;

use crate::common::TestDb;

fn create_test_config(ingest_dir: &str) -> Config {
    crate::common::config_with_ingest_dir(std::path::Path::new(ingest_dir))
}

/// Finds an available port for the test server
fn get_available_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("Failed to bind to port");
    listener.local_addr().unwrap().port()
}

/// Helper struct to manage test server lifecycle
pub struct TestServer {
    pub port: u16,
    pool: DbPool,
    pub ingest_dir: TempDir,
    shutdown: Arc<Notify>,
}

impl TestServer {
    pub async fn new(db: &TestDb) -> Self {
        let port = get_available_port();
        let ingest_dir = TempDir::new().expect("Failed to create temp dir");
        let config = create_test_config(ingest_dir.path().to_str().unwrap());
        let shutdown = Arc::new(Notify::new());

        let pool = db.pool.clone();
        let state = crate::common::state(&pool, config).await;
        let shutdown_clone = shutdown.clone();

        tokio::spawn(async move {
            let server = HttpServer::new(move || rustrak::app::app(&state))
                .bind(("127.0.0.1", port))
                .expect("Failed to bind server")
                .run();

            tokio::select! {
                _ = server => {}
                _ = shutdown_clone.notified() => {}
            }
        });

        crate::common::eventually(|| async {
            tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .ok()
        })
        .await;

        TestServer {
            port,
            pool,
            ingest_dir,
            shutdown,
        }
    }

    pub fn dsn(&self, sentry_key: &str, project_id: i32) -> String {
        format!(
            "http://{}@127.0.0.1:{}/{}",
            sentry_key, self.port, project_id
        )
    }

    /// Waits until the server's own digest has stored `events` events in the
    /// project and consumed everything else it accepted. An SDK's `flush` can
    /// return before its request is answered, so an empty ingest directory
    /// alone does not prove the last event has arrived.
    pub async fn digested(&self, project_id: i32, events: i64) {
        crate::common::eventually(|| async {
            (count_rows(&self.pool, "events", project_id).await >= events
                && !crate::common::has_files(self.ingest_dir.path()))
            .then_some(())
        })
        .await;
    }

    pub fn shutdown(&self) {
        self.shutdown.notify_one();
    }
}

/// Posts one envelope carrying `items` (header, payload) and returns the status.
pub async fn post_items(
    server: &TestServer,
    project: &rustrak::models::Project,
    items: &[(serde_json::Value, serde_json::Value)],
) -> reqwest::StatusCode {
    let event_id = uuid::Uuid::new_v4().simple().to_string();
    let mut envelope = format!("{}\n", serde_json::json!({ "event_id": event_id }));
    for (header, payload) in items {
        let body = payload.to_string();
        let mut header = header.clone();
        header["length"] = serde_json::json!(body.len());
        envelope.push_str(&format!("{header}\n{body}\n"));
    }
    let url = format!(
        "http://127.0.0.1:{}/api/{}/envelope/?sentry_key={}",
        server.port, project.id, project.sentry_key
    );
    reqwest::Client::new()
        .post(&url)
        .header("Content-Type", "application/x-sentry-envelope")
        .body(envelope)
        .send()
        .await
        .expect("ingest request failed")
        .status()
}

pub async fn count_rows(pool: &DbPool, table: &str, project_id: i32) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM {table} WHERE project_id = $1"
    )))
    .bind(project_id)
    .fetch_one(pool)
    .await
    .expect("count rows")
}
