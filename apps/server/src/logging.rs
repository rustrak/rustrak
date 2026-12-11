//! Log timestamp timezone support.
//!
//! Server logs are UTC by default (matches Sentry's own `TIME_ZONE = "UTC"` rule for
//! everything except per-viewer display). `RUSTRAK_LOG_TIMEZONE` (read by
//! [`crate::config::log_timezone`]) lets an operator opt
//! into a display-only conversion for the raw log stream — it never touches event/issue
//! timestamps, which stay UTC in storage and the API regardless of this setting.

use chrono::{DateTime, Utc};
use chrono_tz::Tz;

/// Formats a UTC instant as RFC3339, converted to `tz` if given, else UTC (`...Z`).
pub fn format_log_timestamp(instant: DateTime<Utc>, tz: Option<Tz>) -> String {
    match tz {
        Some(tz) => instant
            .with_timezone(&tz)
            .to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
        None => instant.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
    }
}

/// The access log's format: `Logger::default()`'s, plus the incident id a
/// 5xx echoes in `INCIDENT_ID_HEADER`, so the line with the method and path
/// and the error's own line are greppable as one incident (`-` on every
/// other response).
///
/// The client is `%{r}a`, not `%a`: behind a reverse proxy the peer is
/// always the proxy. The real-IP form reads `Forwarded` / `X-Forwarded-For`
/// and falls back to the peer, the address ingest stores on each event.
/// `scrub_ip` logs `-` in its place (`RUSTRAK_SCRUB_IP_ADDRESSES`).
pub fn access_log_format(scrub_ip: bool) -> String {
    format!(
        "{} \"%r\" %s %b \"%{{Referer}}i\" \"%{{User-Agent}}i\" %T incident=%{{{}}}o",
        if scrub_ip { "-" } else { "%{r}a" },
        crate::error::INCIDENT_ID_HEADER
    )
}
