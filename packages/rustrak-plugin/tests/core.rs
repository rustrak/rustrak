//! The examples of what `ctx.issues()` answers (`tests/core/<type>.v1.json`)
//! read into the SDK's types. The server's tests check what it answers has
//! the same shape, so the two sides cannot drift.

use rustrak_plugin::issues::Event;

#[test]
fn an_issues_latest_event_reads_into_event() {
    let path = format!("{}/tests/core/event.v1.json", env!("CARGO_MANIFEST_DIR"));
    let event: Event = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(event.exception.unwrap().kind.as_deref(), Some("TypeError"));
    assert_eq!(event.tags["region"], "eu");
    assert_eq!(event.environment.as_deref(), Some("production"));
}
