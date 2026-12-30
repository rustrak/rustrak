//! Kill the real binary at each failpoint and check no acknowledged event is
//! lost or stored twice. These pin today's guarantee so the ingest/digest
//! redesign cannot regress it.

use crate::common::crash::{
    assert_acked_events_survive, assert_alerts_survive, assert_plugin_events_survive,
    assert_resolved_alerts_survive,
};

#[tokio::test]
async fn crash_after_spool_fsync_before_link() {
    assert_acked_events_survive("ingest.after_fsync_before_link").await;
}

#[tokio::test]
async fn crash_after_spool_link_before_ack() {
    assert_acked_events_survive("ingest.after_link_before_ack").await;
}

#[tokio::test]
async fn crash_mid_digest_transaction() {
    assert_acked_events_survive("digest.mid_transaction").await;
}

#[tokio::test]
async fn crash_after_digest_commit_before_release() {
    assert_acked_events_survive("digest.after_commit_before_release").await;
}

#[tokio::test]
async fn crash_after_alerts_before_delete() {
    assert_acked_events_survive("digest.after_alerts_before_delete").await;
}

/// The alerts of a batch ran, then the process died before its files went:
/// the replay records nothing new and delivers nothing twice.
#[tokio::test]
async fn crash_after_alerts_before_delete_with_an_alert_rule() {
    assert_alerts_survive("digest.after_alerts_before_delete").await;
}

/// Events queued for a plugin with a batch's alerts, then the process died
/// before its files went: the replay queues none twice.
#[tokio::test]
async fn crash_after_alerts_before_delete_with_a_subscribed_plugin() {
    assert_plugin_events_survive("digest.after_alerts_before_delete").await;
}

/// The batch committed and the process died before its events were queued:
/// the replay queues them.
#[tokio::test]
async fn crash_after_digest_commit_before_release_with_a_subscribed_plugin() {
    assert_plugin_events_survive("digest.after_commit_before_release").await;
}

/// A resolution alerted, then the process died before it left the queue: the
/// next run alerts the rest and not that one again.
#[tokio::test]
async fn crash_after_a_resolved_alert_before_it_leaves_the_queue() {
    assert_resolved_alerts_survive("alerts.after_resolved_before_delete").await;
}

#[actix_web::test]
async fn crash_after_gitlab_commit_before_relay() {
    crate::common::crash::assert_gitlab_write_survives("gitlab.after_commit_before_relay", false)
        .await;
}

#[actix_web::test]
async fn crash_after_gitlab_link_before_backlink() {
    crate::common::crash::assert_gitlab_write_survives("gitlab.after_link_before_backlink", true)
        .await;
}
