//! Scheduled tasks: a plugin's `#[task]` functions run by the host in their
//! crontab's slots, on their own budget, never overlapping themselves.

use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, TimeZone, Utc};
use rustrak::plugins::host::Source;
use rustrak::plugins::package::Package;
use rustrak::plugins::runtime::Runtime;

use crate::common::{self, TestDb, plugins::hello_rtp};

fn at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
}

/// What hello's tasks wrote, in its own database.
fn written(plugins_dir: &Path) -> Vec<String> {
    let db = rusqlite::Connection::open(plugins_dir.join("hello/data.sqlite")).unwrap();
    let mut stmt = db
        .prepare("SELECT path FROM hits WHERE project_id = 0 ORDER BY id")
        .unwrap();
    stmt.query_map([], |r| r.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn the_runtime_calls_a_task_by_name_with_its_slot() {
    let dir = tempfile::tempdir().unwrap();
    let package = Package::read(&hello_rtp()).unwrap();
    let runtime = Runtime::new().unwrap();
    let db = rustrak::plugins::store::PluginDb::open(&dir.path().join("data.sqlite"), 16).unwrap();
    db.migrate(&package.migrations).unwrap();
    let plugin = runtime
        .load("hello", &package.wasm, dir.path(), Some(db.into()))
        .unwrap();
    let run = |name: &str| {
        runtime
            .run_task(
                &plugin,
                name,
                1_700_000_000,
                Duration::from_secs(2),
                crate::common::plugins::hello_settings(),
            )
            .expect("the call itself")
    };

    assert_eq!(run("heartbeat"), Ok(()));
    assert_eq!(run("broken"), Err("broken on purpose".to_string()));
    assert_eq!(run("nothing"), Err("no task nothing".to_string()));
}

#[actix_web::test]
async fn due_tasks_run_in_their_slots_only() {
    let db = TestDb::new().await;
    let config = common::config();
    let state = common::state(&db.pool, config.clone()).await;
    state
        .plugins
        .install(&db.pool, hello_rtp(), Source::Upload)
        .await
        .unwrap();

    let slot = at(2026, 6, 15, 10, 30);
    let started = state.plugins.run_due_tasks(slot);
    let mut names: Vec<_> = started.iter().map(|(n, _)| n.clone()).collect();
    names.sort();
    assert_eq!(names, ["hello/broken", "hello/heartbeat", "hello/slow"]);
    for (_, run) in started {
        run.await.unwrap();
    }
    assert_eq!(
        written(&config.plugins_dir),
        [format!("heartbeat@{}", slot.timestamp())]
    );

    // New Year's midnight is the yearly task's slot too.
    for (_, run) in state.plugins.run_due_tasks(at(2027, 1, 1, 0, 0)) {
        run.await.unwrap();
    }
    assert!(written(&config.plugins_dir).contains(&"yearly".to_string()));
}

#[actix_web::test]
async fn a_task_still_running_is_not_started_again() {
    let db = TestDb::new().await;
    let state = common::state(&db.pool, common::config()).await;
    state
        .plugins
        .install(&db.pool, hello_rtp(), Source::Upload)
        .await
        .unwrap();

    // The second sweep comes before the first's runs could end: `slow`
    // takes half a second, and nothing here yields to it.
    let first = state.plugins.run_due_tasks(at(2026, 6, 15, 10, 30));
    let second = state.plugins.run_due_tasks(at(2026, 6, 15, 10, 31));
    let names: Vec<_> = second.iter().map(|(n, _)| n.as_str()).collect();
    assert!(!names.contains(&"hello/slow"), "{names:?}");

    for (_, run) in first.into_iter().chain(second) {
        run.await.unwrap();
    }
    // Done, it runs again in its next slot.
    let third = state.plugins.run_due_tasks(at(2026, 6, 15, 10, 32));
    assert!(third.iter().any(|(n, _)| n == "hello/slow"));
    for (_, run) in third {
        run.await.unwrap();
    }
}

#[actix_web::test]
async fn an_uninstalled_plugin_runs_no_tasks() {
    let db = TestDb::new().await;
    let state = common::state(&db.pool, common::config()).await;
    state
        .plugins
        .install(&db.pool, hello_rtp(), Source::Upload)
        .await
        .unwrap();
    state
        .plugins
        .uninstall(&db.pool, "hello", false)
        .await
        .unwrap();
    assert!(
        state
            .plugins
            .run_due_tasks(at(2026, 6, 15, 10, 30))
            .is_empty()
    );
}

#[actix_web::test]
async fn a_task_runs_on_the_crontab_the_admin_sets() {
    let db = TestDb::new().await;
    let state = common::state(&db.pool, common::config()).await;
    state
        .plugins
        .install(&db.pool, hello_rtp(), Source::Upload)
        .await
        .unwrap();
    let set = |value: serde_json::Value| {
        let mut patch = serde_json::Map::new();
        patch.insert("digestSchedule".into(), value);
        state
            .plugins
            .set_settings(&db.pool, "hello", None, patch, true)
    };

    // Its default: 09:00 every day.
    assert!(due(&state.plugins, at(2026, 6, 15, 9, 0)).await);
    assert!(!due(&state.plugins, at(2026, 6, 15, 10, 10)).await);

    set(serde_json::json!("*/10 * * * *")).await.unwrap();
    assert!(due(&state.plugins, at(2026, 6, 15, 10, 20)).await);
    assert!(!due(&state.plugins, at(2026, 6, 15, 9, 1)).await);

    // Something that is not a crontab is refused, on the field.
    let err = set(serde_json::json!("every day")).await.unwrap_err();
    assert!(err.to_string().contains("digestSchedule"), "{err}");

    // Empty turns the task off.
    set(serde_json::json!("")).await.unwrap();
    assert!(!due(&state.plugins, at(2026, 6, 15, 9, 0)).await);
}

/// Whether `slot` starts hello's `digest`, every run started awaited.
async fn due(host: &rustrak::plugins::host::PluginHost, slot: DateTime<Utc>) -> bool {
    let mut digest = false;
    for (name, run) in host.run_due_tasks(slot) {
        digest |= name == "hello/digest";
        run.await.unwrap();
    }
    digest
}
