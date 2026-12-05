//! Sends a project's incoming envelopes on to a Sentry DSN (#714), so someone
//! trying Rustrak keeps their Sentry until they decide to switch.
//!
//! Best effort: the SDK never waits for it and a failure is only logged.
//! Relay accepts a forwarded envelope only with one auth, the target's key,
//! and a header `dsn` naming that same key and project (400 `HeaderMismatch`
//! otherwise), so the header line is rewritten and the items go unchanged.

use std::sync::Arc;

use actix_web::HttpRequest;
use bytes::Bytes;
use tokio::sync::Semaphore;
use url::Url;

use crate::services::notification;

/// Bytes of envelopes in flight at once; one that does not fit is dropped,
/// so a slow or dead Sentry cannot grow memory.
const BUDGET: usize = 32 * 1024 * 1024;
/// What a small envelope counts for, so at most 32 are in flight. A larger
/// one than the budget counts for all of it, so it goes alone.
const FLOOR: usize = BUDGET / 32;

/// What the envelope parser accepts for a header line.
const MAX_HEADER_SIZE: usize = 8 * 1024;

/// Set on every forward. A request carrying it is never forwarded, so a DSN
/// that leads back to a Rustrak cannot send an event round forever.
pub const FORWARDED_HEADER: &str = "X-Rustrak-Forwarded";

/// Where a DSN's envelopes go, and the key they go with.
pub struct Target {
    endpoint: Url,
    key: String,
}

/// Splits a Sentry DSN (`https://<key>@<host>[/<path>]/<project_id>`), or
/// `None` when `dsn` is not one.
pub fn parse_dsn(dsn: &str) -> Option<Target> {
    let url = Url::parse(dsn).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || url.username().is_empty()
        || url.host_str().is_none()
    {
        return None;
    }
    let (prefix, project) = url.path().trim_end_matches('/').rsplit_once('/')?;
    if project.is_empty() || !project.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let mut endpoint = url.clone();
    endpoint.set_username("").ok()?;
    endpoint.set_password(None).ok()?;
    endpoint.set_query(None);
    endpoint.set_fragment(None);
    endpoint.set_path(&format!("{prefix}/api/{project}/envelope/"));
    Some(Target {
        endpoint,
        key: url.username().to_string(),
    })
}

/// The envelope with its header's `dsn` set to `dsn`, the rest byte for byte.
fn rewrite_header(envelope: &[u8], dsn: &str) -> Option<Vec<u8>> {
    let end = envelope
        .iter()
        .position(|&b| b == b'\n')
        .unwrap_or(envelope.len());
    // The parser's own limit: past it the header is not even deserialized.
    if end > MAX_HEADER_SIZE {
        return None;
    }
    let mut header: serde_json::Map<String, serde_json::Value> =
        serde_json::from_slice(&envelope[..end]).ok()?;
    header.insert("dsn".to_string(), dsn.into());
    let mut out = serde_json::to_vec(&header).ok()?;
    out.extend_from_slice(&envelope[end..]);
    Some(out)
}

pub struct Forwarder {
    bytes: Arc<Semaphore>,
}

impl Default for Forwarder {
    fn default() -> Self {
        Self {
            bytes: Arc::new(Semaphore::new(BUDGET)),
        }
    }
}

impl Forwarder {
    /// Sends `envelope`, which `req` brought in, to `dsn` in the background.
    pub fn send(&self, dsn: &str, req: &HttpRequest, envelope: &Bytes) {
        let Some(target) = parse_dsn(dsn) else {
            return;
        };
        // Whoever edits the project picks the DSN, so it goes where an alert
        // may go and no further (#504).
        if !notification::destination_allowed(&target.endpoint) {
            log::warn!(
                "Forward to {} refused: not on the public internet",
                target.endpoint
            );
            return;
        }
        let permits = u32::try_from(envelope.len().clamp(FLOOR, BUDGET)).unwrap_or(u32::MAX);
        let Ok(slot) = self.bytes.clone().try_acquire_many_owned(permits) else {
            log::warn!("Forward to {} dropped: too many in flight", target.endpoint);
            return;
        };
        let Some(body) = rewrite_header(envelope, dsn) else {
            return;
        };
        let mut request = notification::shared_http_client()
            .post(target.endpoint.clone())
            .header(FORWARDED_HEADER, "1")
            .header(
                "X-Sentry-Auth",
                format!("Sentry sentry_key={}, sentry_version=7", target.key),
            )
            .header("Content-Type", "application/x-sentry-envelope")
            .body(body);
        for name in ["Origin", "User-Agent"] {
            if let Some(value) = req.headers().get(name).and_then(|v| v.to_str().ok()) {
                request = request.header(name, value);
            }
        }
        // Sentry fills `{{auto}}` user addresses from it, which would
        // otherwise be this server's.
        if let Some(ip) = req.connection_info().realip_remote_addr() {
            request = request.header("X-Forwarded-For", ip);
        }
        tokio::spawn(async move {
            let _slot = slot;
            match request.send().await {
                Ok(response) if !response.status().is_success() => log::debug!(
                    "Forward to {} answered {}",
                    target.endpoint,
                    response.status()
                ),
                Ok(_) => {}
                Err(e) => log::warn!("Forward to {} failed: {e}", target.endpoint),
            }
        });
    }
}
