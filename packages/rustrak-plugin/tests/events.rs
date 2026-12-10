//! The examples of each event's data (`tests/events/<kind>.v1.json`) read
//! into the SDK's types. The server's tests check what it delivers has the
//! same shape, so the two sides cannot drift.

use rustrak_plugin::events::{IssueEvent, IssueStatus, MonitorEvent, ReleaseEvent, Substatus};

fn example(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/events/{name}.v1.json",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

#[test]
fn issue_events_read_into_issue_event() {
    let created: IssueEvent = serde_json::from_str(&example("issue.created")).unwrap();
    assert_eq!(created.issue.short_id, "WEB-12");
    assert_eq!(created.event.environment.as_deref(), Some("production"));
    let unresolved: IssueEvent = serde_json::from_str(&example("issue.unresolved")).unwrap();
    assert_eq!(unresolved.issue.substatus, Some(Substatus::Regressed));
    assert_eq!(unresolved.issue.status, IssueStatus::Unresolved);
}

#[test]
fn release_created_reads_into_release_event() {
    let event: ReleaseEvent = serde_json::from_str(&example("release.created")).unwrap();
    assert_eq!(event.release.version, "1.4.0");
    assert_eq!(event.release.reference.as_deref(), Some("a1b2c3d"));
}

#[test]
fn monitor_failed_reads_into_monitor_event() {
    let event: MonitorEvent = serde_json::from_str(&example("monitor.failed")).unwrap();
    assert_eq!(event.monitor.slug, "nightly-backup");
    assert_eq!(event.reason, "missed");
}

#[test]
fn a_status_this_sdk_does_not_know_still_reads() {
    let json =
        example("issue.created").replace(r#""status": "unresolved""#, r#""status": "snoozed""#);
    let event: IssueEvent = serde_json::from_str(&json).unwrap();
    assert_eq!(event.issue.status, IssueStatus::Unknown);
}
