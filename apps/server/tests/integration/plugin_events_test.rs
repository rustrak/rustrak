//! Core events: what happens in Rustrak reaches the plugins that subscribe
//! to it (`#[on_event]`), in the projects they are active in, once.

use chrono::Utc;
use rustrak::app::AppState;
use rustrak::ingest::EventMetadata;
use rustrak::plugins::host::Source;
use serde_json::Value;
use tempfile::TempDir;

use crate::common::{self, EventBuilder, TestDb, plugins::hello_rtp};

struct Fixture {
    db: TestDb,
    state: AppState,
    project: i32,
    token: String,
    ingest: TempDir,
}

/// `hello` installed and active in one project, `web`.
async fn fixture() -> Fixture {
    let db = TestDb::new().await;
    let ingest = TempDir::new().unwrap();
    let state = common::state(&db.pool, common::config_with_ingest_dir(ingest.path())).await;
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
    let token = common::create_test_token(&db.pool).await;
    Fixture {
        db,
        state,
        project,
        token,
        ingest,
    }
}

impl Fixture {
    /// Stores an error event of `project` and digests it, as ingest would.
    async fn digest(&self, project: i32, event_id: &str, message: &str) {
        self.try_digest(project, event_id, message).await.unwrap();
    }

    async fn try_digest(
        &self,
        project: i32,
        event_id: &str,
        message: &str,
    ) -> rustrak::error::AppResult<()> {
        let event = EventBuilder::new()
            .with_event_id(event_id)
            .with_exception("TypeError", message)
            .build();
        self.digest_json(project, event_id, event).await
    }

    async fn digest_json(
        &self,
        project: i32,
        event_id: &str,
        event: Value,
    ) -> rustrak::error::AppResult<()> {
        common::store_event(
            self.ingest.path(),
            project,
            event_id,
            event.to_string().as_bytes(),
        )
        .await
        .unwrap();
        let metadata = EventMetadata {
            event_id: event_id.to_string(),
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
            .map(|_| ())
    }

    async fn deliver(&self) -> usize {
        self.deliver_at(Utc::now()).await
    }

    async fn deliver_at(&self, now: chrono::DateTime<Utc>) -> usize {
        self.state
            .plugins
            .deliver_events(&self.db.pool, now)
            .await
            .unwrap()
    }

    /// What hello received, by event id: `{kind, project_id, data, deliveries}`.
    async fn received(&self) -> Vec<Value> {
        let app = common::app_with(&self.state).await;
        let req = actix_web::test::TestRequest::get()
            .uri(&format!(
                "/api/projects/{}/plugins/hello/received",
                self.project
            ))
            .insert_header(("Authorization", format!("Bearer {}", self.token)))
            .to_request();
        let body: Value = actix_web::test::call_and_read_body_json(&app, req).await;
        body.as_array().unwrap().clone()
    }
}

fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

#[actix_web::test]
async fn a_new_issue_reaches_a_subscribed_plugin_once() {
    let f = fixture().await;
    let event_id = new_id();
    let event = EventBuilder::new()
        .with_event_id(&event_id)
        .with_exception("TypeError", "cannot read cart")
        .with_level("warning")
        .with_environment("staging")
        .with_release("1.4.0")
        .build();
    f.digest_json(f.project, &event_id, event).await.unwrap();

    // The issue, and the release the event named first.
    assert_eq!(f.deliver().await, 2);
    // Nothing left to deliver: a second pass sends nothing again.
    assert_eq!(f.deliver().await, 0);

    let received = f.of_kind("issue.created").await;
    assert_eq!(received.len(), 1, "{received:?}");
    let got = &received[0];
    assert_eq!(got["id"], format!("issue.created:{}:{event_id}", f.project));
    assert_eq!(got["kind"], "issue.created");
    assert_eq!(got["project_id"], f.project);
    assert_eq!(got["deliveries"], 1);
    let data: Value = serde_json::from_str(got["data"].as_str().unwrap()).unwrap();
    assert_eq!(data["issue"]["title"], "TypeError: cannot read cart");
    assert_eq!(data["issue"]["substatus"], "new");
    assert_eq!(data["issue"]["first_release"], "1.4.0");
    assert_eq!(data["event"]["id"], event_id);
    assert_eq!(data["event"]["level"], "warning");
    assert_eq!(data["event"]["environment"], "staging");
    assert_eq!(data["event"]["release"], "1.4.0");
    assert_eq!(data["project"]["slug"], "web");
    // No public address configured: no link to give.
    assert_eq!(data["issue"]["url"], Value::Null);
}

impl Fixture {
    async fn call(&self, req: actix_web::test::TestRequest) -> actix_web::http::StatusCode {
        let app = common::app_with(&self.state).await;
        let req = req
            .insert_header(("Authorization", format!("Bearer {}", self.token)))
            .to_request();
        actix_web::test::call_service(&app, req).await.status()
    }

    async fn create_release(&self, version: &str) -> actix_web::http::StatusCode {
        self.call(
            actix_web::test::TestRequest::post()
                .uri("/api/0/projects/org/web/releases/")
                .set_json(serde_json::json!({ "version": version })),
        )
        .await
    }

    /// A check-in of `nightly` (a daily monitor) with `status`, as an SDK
    /// sends it.
    async fn check_in(&self, status: &str) {
        let key: String = sqlx::query_scalar("SELECT sentry_key FROM projects WHERE id = $1")
            .bind(self.project)
            .fetch_one(&self.db.pool)
            .await
            .map(|k: uuid::Uuid| k.simple().to_string())
            .unwrap();
        let item = serde_json::json!({
            "check_in_id": uuid::Uuid::new_v4().simple().to_string(),
            "monitor_slug": "nightly",
            "status": status,
            "monitor_config": {"schedule": {"type": "crontab", "value": "0 3 * * *"}},
        })
        .to_string();
        let body = format!(
            "{{}}\n{{\"type\":\"check_in\",\"length\":{}}}\n{item}",
            item.len()
        );
        let app = common::app_with(&self.state).await;
        let req = actix_web::test::TestRequest::post()
            .uri(&format!("/api/{}/envelope/", self.project))
            .insert_header((
                "X-Sentry-Auth",
                format!("Sentry sentry_key={key}, sentry_version=7"),
            ))
            .set_payload(body)
            .to_request();
        assert!(
            actix_web::test::call_service(&app, req)
                .await
                .status()
                .is_success()
        );
    }

    async fn pending(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM plugin_deliveries WHERE done_at IS NULL")
            .fetch_one(&self.db.pool)
            .await
            .unwrap()
    }

    async fn rows(&self) -> i64 {
        sqlx::query_scalar("SELECT count(*) FROM plugin_deliveries")
            .fetch_one(&self.db.pool)
            .await
            .unwrap()
    }

    async fn of_kind(&self, kind: &str) -> Vec<Value> {
        self.received()
            .await
            .into_iter()
            .filter(|r| r["kind"] == kind)
            .collect()
    }
}

fn data(received: &Value) -> Value {
    serde_json::from_str(received["data"].as_str().unwrap()).unwrap()
}

#[actix_web::test]
async fn an_event_digested_again_is_not_delivered_twice() {
    let f = fixture().await;
    let event_id = new_id();
    f.digest(f.project, &event_id, "cannot read cart").await;
    f.deliver().await;
    // The same file again, as a crash before its removal leaves it: the
    // replay finds the event stored and queues nothing new.
    f.digest(f.project, &event_id, "cannot read cart").await;
    assert_eq!(f.pending().await, 0);
    assert_eq!(f.deliver().await, 0);
    let received = f.received().await;
    assert_eq!(received.len(), 1);
    assert_eq!(received[0]["deliveries"], 1);
}

#[actix_web::test]
async fn an_event_queued_before_a_crash_is_queued_once_by_the_replay() {
    let f = fixture().await;
    let event_id = new_id();
    f.digest(f.project, &event_id, "cannot read cart").await;
    f.digest(f.project, &event_id, "cannot read cart").await;
    assert_eq!(f.rows().await, 1, "one row per plugin and event");
    assert_eq!(f.deliver().await, 1);
    assert_eq!(f.received().await[0]["deliveries"], 1);
}

/// The digest committed the event and stopped before its alerts, as a
/// crash there leaves it: the file's replay queues what the first run never
/// reached.
#[actix_web::test]
async fn an_event_whose_digest_stopped_after_its_commit_is_queued_by_the_replay() {
    let f = fixture().await;
    let event_id = new_id();
    f.state.processors.errors.fail_after_commit_once_for_test();
    assert!(
        f.try_digest(f.project, &event_id, "cannot read cart")
            .await
            .is_err()
    );
    assert_eq!(f.rows().await, 0, "stopped before it queued anything");
    f.digest(f.project, &event_id, "cannot read cart").await;
    assert_eq!(f.deliver().await, 1);
    let received = f.received().await;
    assert_eq!(received.len(), 1);
    assert_eq!(
        received[0]["id"],
        format!("issue.created:{}:{event_id}", f.project)
    );
}

#[actix_web::test]
async fn a_plugin_receives_nothing_from_a_project_it_is_not_active_in() {
    let f = fixture().await;
    let (other, _) = common::create_ingest_project(&f.db.pool, "api").await;
    f.digest(other, &new_id(), "elsewhere").await;
    assert_eq!(f.rows().await, 0);
}

#[actix_web::test]
async fn a_plugin_active_in_every_project_receives_from_one_created_later() {
    let f = fixture().await;
    f.state
        .plugins
        .set_projects(&f.db.pool, "hello", true, None)
        .await
        .unwrap();
    let (later, _) = common::create_ingest_project(&f.db.pool, "api").await;
    f.digest(later, &new_id(), "elsewhere").await;
    assert_eq!(f.rows().await, 1);
}

#[actix_web::test]
async fn a_plugin_turned_off_in_a_project_stops_receiving_from_it() {
    let f = fixture().await;
    f.state
        .plugins
        .set_projects(&f.db.pool, "hello", false, Some(&[]))
        .await
        .unwrap();
    f.digest(f.project, &new_id(), "after").await;
    assert_eq!(f.rows().await, 0);
}

#[actix_web::test]
async fn a_regression_is_issue_unresolved() {
    let f = fixture().await;
    f.digest(f.project, &new_id(), "cannot read cart").await;
    sqlx::query("UPDATE issues SET status = 'resolved', substatus = NULL")
        .execute(&f.db.pool)
        .await
        .unwrap();
    let again = new_id();
    f.digest(f.project, &again, "cannot read cart").await;
    f.deliver().await;

    let unresolved = f.of_kind("issue.unresolved").await;
    assert_eq!(unresolved.len(), 1, "{:?}", f.received().await);
    assert_eq!(
        unresolved[0]["id"],
        format!("issue.unresolved:{}:{again}", f.project)
    );
    let data = data(&unresolved[0]);
    assert_eq!(data["issue"]["status"], "unresolved");
    assert_eq!(data["issue"]["substatus"], "regressed");
}

#[actix_web::test]
async fn a_new_release_is_delivered_once_and_an_existing_one_never() {
    let f = fixture().await;
    assert_eq!(f.create_release("1.4.0").await.as_u16(), 201);
    // sentry-cli creates the release on every build: 208, nothing new.
    assert_eq!(f.create_release("1.4.0").await.as_u16(), 208);
    f.deliver().await;

    let releases = f.of_kind("release.created").await;
    assert_eq!(releases.len(), 1);
    let data = data(&releases[0]);
    assert_eq!(data["release"]["version"], "1.4.0");
    assert_eq!(data["project"]["slug"], "web");
}

#[actix_web::test]
async fn a_failed_check_in_is_monitor_failed() {
    let f = fixture().await;
    f.check_in("error").await;
    f.deliver().await;

    let failures = f.of_kind("monitor.failed").await;
    assert_eq!(failures.len(), 1, "{:?}", f.received().await);
    let data = data(&failures[0]);
    assert_eq!(data["reason"], "error");
    assert_eq!(data["monitor"]["slug"], "nightly");
    let id = failures[0]["id"].as_str().unwrap();
    let check_in = data["check_in_id"].as_str().unwrap();
    assert!(id.starts_with("monitor.failed:"), "{id}");
    assert!(id.ends_with(&format!(":{check_in}:error")), "{id}");
}

#[actix_web::test]
async fn a_good_check_in_is_no_event() {
    let f = fixture().await;
    f.check_in("ok").await;
    assert_eq!(f.rows().await, 0);
}

#[actix_web::test]
async fn an_event_the_plugin_fails_is_retried_then_dropped() {
    let f = fixture().await;
    // hello fails every release whose version starts with "fail".
    f.create_release("fail-1").await;
    let mut now = Utc::now();
    let deliver = |now| f.deliver_at(now);
    assert_eq!(deliver(now).await, 1);
    assert_eq!(f.pending().await, 1, "kept for another try");
    // Not again at once: it backs off.
    assert_eq!(deliver(now).await, 0);
    for _ in 0..2 {
        now += chrono::Duration::hours(1);
        assert_eq!(deliver(now).await, 1);
    }
    assert_eq!(f.pending().await, 0, "dropped after its last attempt");
    assert_eq!(deliver(now + chrono::Duration::hours(1)).await, 0);
}

#[actix_web::test]
async fn a_failing_event_does_not_hold_back_the_others_of_its_batch() {
    let f = fixture().await;
    f.create_release("fail-1").await;
    f.create_release("1.0.0").await;
    assert_eq!(f.deliver().await, 2);
    let releases = f.of_kind("release.created").await;
    assert_eq!(releases.len(), 1);
    assert_eq!(data(&releases[0])["release"]["version"], "1.0.0");
    assert_eq!(f.pending().await, 1);
}

/// A handler that traps ends its whole call: the events after it in the
/// batch never ran, so they are not charged for it.
#[actix_web::test]
async fn a_trapping_event_does_not_use_up_the_others_of_its_batch() {
    let f = fixture().await;
    f.create_release("trap-1").await;
    f.create_release("1.0.0").await;
    let mut now = Utc::now();
    for _ in 0..3 {
        f.deliver_at(now).await;
        now += chrono::Duration::hours(1);
    }
    let releases = f.of_kind("release.created").await;
    assert_eq!(releases.len(), 1, "{:?}", f.received().await);
    assert_eq!(data(&releases[0])["release"]["version"], "1.0.0");
}

#[actix_web::test]
async fn uninstalling_a_plugin_drops_its_pending_events() {
    let f = fixture().await;
    f.digest(f.project, &new_id(), "cannot read cart").await;
    f.state
        .plugins
        .uninstall(&f.db.pool, "hello", false)
        .await
        .unwrap();
    assert_eq!(f.rows().await, 0);
    f.digest(f.project, &new_id(), "after").await;
    assert_eq!(
        f.rows().await,
        0,
        "an uninstalled plugin subscribes to nothing"
    );
}

#[actix_web::test]
async fn a_full_queue_drops_new_events() {
    let f = fixture().await;
    // 10 000 events already waiting for hello.
    sqlx::query(
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 10000) \
         INSERT INTO plugin_deliveries \
         (plugin_id, event_id, kind, version, project_id, occurred_at, data, run_at) \
         SELECT 'hello', 'x:' || i, 'issue.created', 1, $1, 0, '{}', 0 FROM n",
    )
    .bind(f.project)
    .execute(&f.db.pool)
    .await
    .unwrap();
    f.digest(f.project, &new_id(), "one too many").await;
    assert_eq!(f.rows().await, 10_000);
}

#[actix_web::test]
async fn delivered_events_are_forgotten_after_a_week() {
    let f = fixture().await;
    f.digest(f.project, &new_id(), "cannot read cart").await;
    f.deliver().await;
    assert_eq!(f.rows().await, 1, "kept, so a replay finds it");
    f.state
        .plugins
        .deliver_events(&f.db.pool, Utc::now() + chrono::Duration::days(8))
        .await
        .unwrap();
    assert_eq!(f.rows().await, 0);
}

#[actix_web::test]
async fn a_user_feedback_is_an_issue_created_in_the_feedback_category() {
    let f = fixture().await;
    let event_id = new_id();
    let feedback = serde_json::json!({
        "event_id": event_id,
        "type": "feedback",
        "contexts": {"feedback": {"message": "Love it"}},
    });
    f.digest_json(f.project, &event_id, feedback).await.unwrap();
    f.deliver().await;
    let created = f.of_kind("issue.created").await;
    assert_eq!(created.len(), 1);
    assert_eq!(data(&created[0])["issue"]["issue_category"], "feedback");
}

#[actix_web::test]
async fn a_missed_check_in_found_by_the_sweep_is_monitor_failed() {
    let f = fixture().await;
    f.check_in("ok").await;
    let failures = rustrak::services::monitor::MonitorService::sweep(
        &f.db.pool,
        f.state.plugins.events(),
        Utc::now() + chrono::Duration::days(2),
    )
    .await
    .unwrap();
    assert!(!failures.is_empty());
    f.deliver().await;
    let missed = f.of_kind("monitor.failed").await;
    assert_eq!(missed.len(), failures.len());
    assert_eq!(data(&missed[0])["reason"], "missed");
}

#[actix_web::test]
async fn events_of_one_batch_all_reach_the_plugin() {
    let f = fixture().await;
    f.digest(f.project, &new_id(), "first").await;
    f.digest(f.project, &new_id(), "second").await;
    assert_eq!(f.deliver().await, 2);
    assert_eq!(f.received().await.len(), 2);
}

/// Every key path of `value`, with its JSON type; `None` where it is null,
/// which says nothing of the type.
fn shape(
    value: &Value,
    at: &str,
    out: &mut std::collections::BTreeMap<String, Option<&'static str>>,
) {
    let kind = match value {
        Value::Object(fields) => {
            for (k, v) in fields {
                shape(v, &format!("{at}.{k}"), out);
            }
            return;
        }
        Value::Null => None,
        Value::Bool(_) => Some("bool"),
        Value::Number(_) => Some("number"),
        Value::String(_) => Some("string"),
        Value::Array(_) => Some("array"),
    };
    out.insert(at.to_string(), kind);
}

/// What Rustrak delivered for `kind` against the SDK's example of it: the
/// same fields, of the same types where both have a value.
fn assert_shape(kind: &str, delivered: &Value) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../../packages/rustrak-plugin/tests/events/{kind}.v1.json"
    ));
    let example: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let (mut got, mut want) = (Default::default(), Default::default());
    shape(delivered, "", &mut got);
    shape(&example, "", &mut want);
    assert_eq!(
        got.keys().collect::<Vec<_>>(),
        want.keys().collect::<Vec<_>>(),
        "{kind}: the fields differ"
    );
    for (key, ty) in &got {
        if let (Some(a), Some(b)) = (ty, want[key]) {
            assert_eq!(*a, b, "{kind}: {key} is a {a}, documented as a {b}");
        }
    }
}

#[actix_web::test]
async fn each_event_has_the_shape_of_its_documented_example() {
    let f = fixture().await;
    f.digest(f.project, &new_id(), "cannot read cart").await;
    sqlx::query("UPDATE issues SET status = 'resolved', substatus = NULL")
        .execute(&f.db.pool)
        .await
        .unwrap();
    f.digest(f.project, &new_id(), "cannot read cart").await;
    f.create_release("1.4.0").await;
    f.check_in("error").await;
    f.deliver().await;
    for kind in [
        "issue.created",
        "issue.unresolved",
        "release.created",
        "monitor.failed",
    ] {
        let got = f.of_kind(kind).await;
        assert!(!got.is_empty(), "no {kind} delivered");
        assert_shape(kind, &data(&got[0]));
    }
}

/// Sentry creates the release an event names; that is a release created.
#[actix_web::test]
async fn a_release_first_named_by_an_event_is_release_created_once() {
    let f = fixture().await;
    for message in ["first", "second"] {
        let event_id = new_id();
        let event = EventBuilder::new()
            .with_event_id(&event_id)
            .with_exception("TypeError", message)
            .with_release("2.0.0")
            .build();
        f.digest_json(f.project, &event_id, event).await.unwrap();
    }
    f.deliver().await;
    let releases = f.of_kind("release.created").await;
    assert_eq!(releases.len(), 1);
    assert_eq!(data(&releases[0])["release"]["version"], "2.0.0");
}

/// An event id is unique within a project only: the same one sent to two
/// projects (a forward DSN does that) is two events.
#[actix_web::test]
async fn the_same_event_id_in_two_projects_is_two_events() {
    let f = fixture().await;
    let (other, _) = common::create_ingest_project(&f.db.pool, "api").await;
    f.state
        .plugins
        .set_projects(&f.db.pool, "hello", false, Some(&[f.project, other]))
        .await
        .unwrap();
    let event_id = new_id();
    f.digest(f.project, &event_id, "cannot read cart").await;
    f.digest(other, &event_id, "cannot read cart").await;
    assert_eq!(f.rows().await, 2);
}

/// A check-in id is unique within a monitor only.
#[test]
fn failures_of_two_monitors_with_one_check_in_id_are_two_events() {
    use rustrak::models::monitor::{FailureReason, MonitorFailure};
    let failure = |env: uuid::Uuid| MonitorFailure {
        project_id: 1,
        monitor_slug: "nightly".into(),
        monitor_name: "Nightly".into(),
        environment: "production".into(),
        monitor_environment_id: env,
        check_in_id: uuid::Uuid::nil(),
        reason: FailureReason::Error,
        occurred_at: Utc::now(),
    };
    let events = rustrak::plugins::events::PluginEvents::default();
    let a = events.monitor_failed(&failure(uuid::Uuid::new_v4())).id;
    let b = events.monitor_failed(&failure(uuid::Uuid::new_v4())).id;
    assert_ne!(a, b);
}

/// An uninstall that lands between the index lookup and the insert: the
/// event is not queued for the plugin that went, and the change behind it
/// still commits.
#[actix_web::test]
async fn an_event_published_as_its_plugin_is_uninstalled_queues_nothing_for_it() {
    let f = fixture().await;
    sqlx::query("UPDATE plugins SET state = 'uninstalled' WHERE id = 'hello'")
        .execute(&f.db.pool)
        .await
        .unwrap();
    f.digest(f.project, &new_id(), "after uninstall").await;
    assert_eq!(f.rows().await, 0);

    sqlx::query("DELETE FROM plugins WHERE id = 'hello'")
        .execute(&f.db.pool)
        .await
        .unwrap();
    f.digest(f.project, &new_id(), "after purge").await;
    assert_eq!(f.rows().await, 0);
}
