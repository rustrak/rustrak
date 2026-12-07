//! Forwarding (#714) under the alerts' network rule. This binary never lets
//! alerts reach private networks, so the refusal is what it sees.

use actix_web::web::Bytes;
use rustrak::ingest::forward::Forwarder;
use std::sync::atomic::Ordering;

/// Whoever edits a project picks the DSN, so like an alert URL it must not
/// reach the server's own network.
#[actix_web::test]
async fn a_forward_to_a_private_address_is_refused_without_connecting() {
    for host in ["127.0.0.1", "localhost"] {
        let (addr, reached) = super::notification_test::internal_service().await;
        let req = actix_web::test::TestRequest::default().to_http_request();
        Forwarder::default().send(
            &format!("http://0123456789abcdef@{host}:{}/42", addr.port()),
            &req,
            &Bytes::from_static(b"{}\n"),
        );
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        assert!(!reached.load(Ordering::SeqCst), "{host}");
    }
}
