//! Uptime monitors (Sentry Uptime Monitoring).
//!
//! The server requests a URL on an interval and opens an issue when it stops
//! answering. Sentry runs the requests in its `uptime-checker` service; the
//! configuration and its limits mirror Sentry's `uptime/types.py` and
//! `uptime/endpoints/validators.py`.

use crate::error::{AppError, AppResult};
pub use crate::models::uptime_assertion::Assertion;
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Sentry's `CheckInterval`.
pub const INTERVALS: [u32; 6] = [60, 300, 600, 1200, 1800, 3600];
pub const MIN_TIMEOUT_MS: u32 = 1_000;
pub const MAX_TIMEOUT_MS: u32 = 60_000;
pub const MAX_URL_LENGTH: usize = 255;
/// Headers a monitor may not set.
const RESERVED_HEADERS: [&str; 5] = [
    // Could name the headers a proxy on the way must drop.
    "connection",
    "host",
    "content-length",
    "transfer-encoding",
    "sentry-trace",
];
/// Sentry's `MAX_REQUEST_SIZE_BYTES`: request line, headers and body.
pub const MAX_REQUEST_SIZE_BYTES: usize = 1_000;
pub const DEFAULT_DOWNTIME_THRESHOLD: u32 = 3;
pub const DEFAULT_RECOVERY_THRESHOLD: u32 = 1;
/// Bounds of the thresholds, as a cron monitor's.
pub const MAX_THRESHOLD: u32 = crate::models::monitor::MAX_THRESHOLD as u32;

/// Sentry's `SupportedHTTPMethods`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "UPPERCASE")]
pub enum UptimeMethod {
    #[default]
    Get,
    Post,
    Head,
    Put,
    Delete,
    Patch,
    Options,
}

impl UptimeMethod {
    pub fn as_reqwest(self) -> reqwest::Method {
        match self {
            Self::Get => reqwest::Method::GET,
            Self::Post => reqwest::Method::POST,
            Self::Head => reqwest::Method::HEAD,
            Self::Put => reqwest::Method::PUT,
            Self::Delete => reqwest::Method::DELETE,
            Self::Patch => reqwest::Method::PATCH,
            Self::Options => reqwest::Method::OPTIONS,
        }
    }
}

/// A validated uptime check, every default filled in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UptimeConfig {
    pub url: String,
    pub method: UptimeMethod,
    /// `[name, value]` pairs, sent as given. Every response shows the values
    /// as `****`.
    pub headers: Vec<(String, String)>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub body: Option<String>,
    /// One of 60, 300, 600, 1200, 1800 or 3600.
    pub interval_seconds: u32,
    pub timeout_ms: u32,
    /// Consecutive failed checks before the monitor is down.
    pub downtime_threshold: u32,
    /// Consecutive successful checks before it is up again.
    pub recovery_threshold: u32,
    /// Sends the request's `sentry-trace` header as sampled.
    pub trace_sampling: bool,
    /// What the response must pass, Sentry's; `null` checks for a 2xx.
    #[serde(default)]
    #[cfg_attr(feature = "openapi", schema(required))]
    pub assertion: Option<Assertion>,
}

impl UptimeConfig {
    /// Sentry's `compute_http_request_size`.
    fn request_size(&self) -> usize {
        let method = serde_json::to_value(self.method)
            .ok()
            .and_then(|m| m.as_str().map(str::len))
            .unwrap_or(0);
        let line = method + 1 + self.url.len() + " HTTP/1.1\r\n".len();
        let headers: usize = self
            .headers
            .iter()
            .map(|(name, value)| name.len() + value.len() + 2)
            .sum();
        let body = self.body.as_ref().map_or(0, |b| b.len() + 2);
        line + headers + body
    }

    /// The config as a response shows it: header values masked.
    pub fn masked(mut self) -> Self {
        for (_, value) in &mut self.headers {
            *value = crate::models::alert::SECRET_MASK.to_string();
        }
        self
    }
}

/// An uptime check as the dashboard sends it: every field optional.
#[derive(Debug, Clone, Default, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UptimeConfigInput {
    #[schemars(description = "http(s) URL to request (max 255 characters); required on create")]
    pub url: Option<String>,
    #[schemars(description = "HTTP method (default GET)")]
    pub method: Option<UptimeMethod>,
    /// Extra request headers as `[name, value]` pairs. A value sent back as
    /// `****` keeps the stored one, unless the URL moved to another scheme,
    /// host or port or the number of headers of that name changed: then the
    /// values must be sent again. `connection`, `host`, `content-length`,
    /// `transfer-encoding` and `sentry-trace` are refused.
    #[schemars(
        description = "Extra request headers as [name, value] pairs. A value sent as **** keeps the stored one, unless the URL moves to another scheme, host or port or the number of headers of that name changes: then send the values again. Left out, the headers stay; [] removes them all"
    )]
    pub headers: Option<Vec<(String, String)>>,
    #[schemars(description = "Request body")]
    pub body: Option<String>,
    /// Seconds between checks: 60, 300, 600, 1200, 1800 or 3600.
    #[schemars(description = "Seconds between checks: 60, 300, 600, 1200, 1800 or 3600")]
    pub interval_seconds: Option<u32>,
    #[cfg_attr(feature = "openapi", schema(minimum = 1000, maximum = 60000))]
    #[schemars(description = "Request timeout in ms (1000-60000)")]
    pub timeout_ms: Option<u32>,
    #[cfg_attr(feature = "openapi", schema(minimum = 1, maximum = 720))]
    #[schemars(description = "Consecutive failures before the monitor is down (default 3)")]
    pub downtime_threshold: Option<u32>,
    #[cfg_attr(feature = "openapi", schema(minimum = 1, maximum = 720))]
    #[schemars(description = "Consecutive successes before it recovers (default 1)")]
    pub recovery_threshold: Option<u32>,
    #[schemars(description = "Send the sentry-trace header as sampled")]
    pub trace_sampling: Option<bool>,
    /// What the response must pass, in Sentry's shape: `{"root": op}`, an
    /// op being `and`/`or` (`children`), `not` (`operand`),
    /// `status_code_check`, `json_path` or `header_check`. With one, a non-2xx
    /// answer passes if the assertion does. Absent keeps it; `null` removes
    /// it, back to checking for a 2xx.
    #[serde(default, deserialize_with = "explicit_null")]
    #[cfg_attr(feature = "openapi", schema(value_type = Option<Assertion>))]
    #[schemars(
        with = "Option<Assertion>",
        description = "Sentry's uptime assertion: {\"root\": op}. Ops: and/or {children}, not {operand}, status_code_check {value, operator}, json_path {value: RFC 9535 path, operator, operand: {jsonpath_op: none|literal|glob}}, header_check {key_op, key_operand, value_op, value_operand: {header_op: none|literal|glob}}. operator is {cmp: equals|not_equal|less_than|greater_than|always|never}. With one, a non-2xx answer passes if it does. Absent keeps it; null removes it"
    )]
    pub assertion: Option<Option<Assertion>>,
}

/// Keeps a missing key (`None`) apart from an explicit `null` (`Some(None)`).
fn explicit_null<'de, D>(deserializer: D) -> Result<Option<Option<Assertion>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<Assertion>::deserialize(deserializer).map(Some)
}

impl UptimeConfigInput {
    /// Validates the input. A field left out keeps its value in `existing`,
    /// and otherwise takes Sentry's default.
    pub fn validate(self, existing: Option<&UptimeConfig>) -> AppResult<UptimeConfig> {
        let required = |name: &str| invalid(&format!("{name} is required"));

        let url = self
            .url
            .or_else(|| existing.map(|c| c.url.clone()))
            .ok_or_else(|| required("url"))?;
        validate_url(&url)?;

        let interval_seconds = self
            .interval_seconds
            .or_else(|| existing.map(|c| c.interval_seconds))
            .ok_or_else(|| required("interval_seconds"))?;
        if !INTERVALS.contains(&interval_seconds) {
            return Err(invalid(
                "interval_seconds must be one of 60, 300, 600, 1200, 1800 or 3600",
            ));
        }

        let timeout_ms = self
            .timeout_ms
            .or_else(|| existing.map(|c| c.timeout_ms))
            .ok_or_else(|| required("timeout_ms"))?;
        if !(MIN_TIMEOUT_MS..=MAX_TIMEOUT_MS).contains(&timeout_ms) {
            return Err(invalid(&format!(
                "timeout_ms must be between {MIN_TIMEOUT_MS} and {MAX_TIMEOUT_MS}"
            )));
        }

        let mask = crate::models::alert::SECRET_MASK;
        // Stored values never follow the monitor to another origin: whoever
        // edits it may not be allowed to read them, and would otherwise
        // send them to a server of their own.
        let same_origin = existing.is_none_or(|c| origin(&c.url) == origin(&url));
        let stored: &[(String, String)] = match existing {
            Some(c) if same_origin => &c.headers,
            _ => &[],
        };
        let mut headers = match self.headers {
            Some(headers) => headers,
            None if same_origin => stored.to_vec(),
            None if existing.is_some_and(|c| !c.headers.is_empty()) => {
                return Err(invalid(
                    "the URL moved to another origin: send the headers again",
                ));
            }
            None => Vec::new(),
        };
        // A name whose count changed (one of two same-named headers removed)
        // would shift its masks onto the wrong stored values.
        let count = |list: &[(String, String)], name: &str| {
            list.iter()
                .filter(|(n, _)| n.eq_ignore_ascii_case(name))
                .count()
        };
        for (name, value) in &headers {
            if value == mask && count(&headers, name) != count(stored, name) {
                return Err(invalid(&format!(
                    "header {name:?}: the headers of that name changed; send their values again"
                )));
            }
        }
        // A value sent back as the mask a response showed keeps the stored
        // one, as an alert webhook's headers do: the nth occurrence of a name
        // (case-insensitive) takes the nth stored value of that name.
        for i in 0..headers.len() {
            if headers[i].1 != mask {
                continue;
            }
            let name = headers[i].0.clone();
            let nth = headers[..i]
                .iter()
                .filter(|(n, _)| n.eq_ignore_ascii_case(&name))
                .count();
            headers[i].1 = stored
                .iter()
                .filter(|(n, _)| n.eq_ignore_ascii_case(&name))
                .nth(nth)
                .map(|(_, v)| v.clone())
                .ok_or_else(|| {
                    invalid(&format!(
                        "header {name:?}: \"{mask}\" stands for a stored value and there is none; send the real value"
                    ))
                })?;
        }
        for (name, value) in &headers {
            // Rustrak sets these: a second sentry-trace would split the
            // trace, a Host would send stored values to another virtual host
            // behind the same address, and the framing ones would corrupt
            // the request. Alert webhooks refuse the same.
            if RESERVED_HEADERS
                .iter()
                .any(|r| name.eq_ignore_ascii_case(r))
            {
                return Err(invalid(&format!("the {name} header is set by Rustrak")));
            }
            if reqwest::header::HeaderName::try_from(name.as_str()).is_err()
                || reqwest::header::HeaderValue::from_str(value).is_err()
            {
                return Err(invalid(&format!(
                    "header {name:?} is not a valid HTTP header"
                )));
            }
        }

        let threshold =
            |input: Option<u32>, current: Option<u32>, default: u32, name: &str| match input
                .or(current)
                .unwrap_or(default)
            {
                n if (1..=MAX_THRESHOLD).contains(&n) => Ok(n),
                _ => Err(invalid(&format!(
                    "{name} must be between 1 and {MAX_THRESHOLD}"
                ))),
            };

        let config = UptimeConfig {
            url,
            method: self
                .method
                .or_else(|| existing.map(|c| c.method))
                .unwrap_or_default(),
            headers,
            // An empty body clears the one there was.
            body: match self.body {
                Some(body) => Some(body).filter(|b| !b.is_empty()),
                None => existing.and_then(|c| c.body.clone()),
            },
            interval_seconds,
            timeout_ms,
            downtime_threshold: threshold(
                self.downtime_threshold,
                existing.map(|c| c.downtime_threshold),
                DEFAULT_DOWNTIME_THRESHOLD,
                "downtime_threshold",
            )?,
            recovery_threshold: threshold(
                self.recovery_threshold,
                existing.map(|c| c.recovery_threshold),
                DEFAULT_RECOVERY_THRESHOLD,
                "recovery_threshold",
            )?,
            trace_sampling: self
                .trace_sampling
                .or_else(|| existing.map(|c| c.trace_sampling))
                .unwrap_or(false),
            assertion: match self.assertion {
                Some(assertion) => assertion,
                None => existing.and_then(|c| c.assertion.clone()),
            },
        };
        if let Some(assertion) = &config.assertion {
            assertion.validate().map_err(|e| invalid(&e))?;
        }
        if config.request_size() > MAX_REQUEST_SIZE_BYTES {
            return Err(invalid(&format!(
                "the request is larger than {MAX_REQUEST_SIZE_BYTES} bytes"
            )));
        }
        Ok(config)
    }
}

/// Scheme, host and port: where a request goes.
fn origin(url: &str) -> Option<(String, String, Option<u16>)> {
    let u = url::Url::parse(url).ok()?;
    Some((
        u.scheme().to_string(),
        u.host_str()?.to_ascii_lowercase(),
        u.port_or_known_default(),
    ))
}

fn validate_url(url: &str) -> AppResult<()> {
    if url.chars().count() > MAX_URL_LENGTH {
        return Err(invalid(&format!(
            "url is longer than {MAX_URL_LENGTH} characters"
        )));
    }
    match url::Url::parse(url) {
        // Credentials go in a header, which is masked; the URL is shown on
        // every response, the outage issue and its alerts.
        Ok(u) if !u.username().is_empty() || u.password().is_some() => Err(invalid(
            "url must not contain credentials: send them in a header",
        )),
        Ok(u) if matches!(u.scheme(), "http" | "https") && u.host().is_some() => Ok(()),
        _ => Err(invalid("url must be an http or https URL")),
    }
}

fn invalid(message: &str) -> AppError {
    AppError::Validation(format!("Invalid uptime monitor: {message}"))
}

/// Whether a monitor runs its checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum UptimeMonitorStatus {
    Active,
    Disabled,
}

impl UptimeMonitorStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Disabled => "disabled",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "disabled" => Self::Disabled,
            _ => Self::Active,
        }
    }
}

/// Whether the URL is up: Sentry's `UptimeStatus`. It turns `Failed` after
/// `downtime_threshold` failed checks in a row and back to `Ok` only after
/// `recovery_threshold` successful ones, so a monitor recovering stays
/// `Failed` until then. It is the monitor's health, not the state of its
/// issue, which can be resolved by hand while it is down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum UptimeStatus {
    Ok,
    Failed,
}

impl UptimeStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Failed => "failed",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "failed" => Self::Failed,
            _ => Self::Ok,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UptimeMonitorResponse {
    pub id: uuid::Uuid,
    pub name: String,
    pub environment: String,
    pub status: UptimeMonitorStatus,
    pub uptime_status: UptimeStatus,
    pub config: UptimeConfig,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub next_check_at: Option<DateTime<Utc>>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub last_checked_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

/// Body of `POST /api/projects/{project_id}/uptime`.
#[derive(Debug, Clone, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct CreateUptimeMonitor {
    #[schemars(description = "Display name (max 128 characters)")]
    pub name: String,
    /// The environment of the issues it opens; `production` when left out.
    pub environment: Option<String>,
    #[schemars(description = "The check; url, interval_seconds and timeout_ms are required")]
    pub config: UptimeConfigInput,
}

/// Body of `PUT /api/projects/{project_id}/uptime/{id}`. Fields left out keep
/// their value, including each field of `config`.
#[derive(Debug, Clone, Default, Deserialize, schemars::JsonSchema)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UpdateUptimeMonitor {
    #[schemars(description = "New name")]
    pub name: Option<String>,
    #[schemars(description = "New environment")]
    pub environment: Option<String>,
    #[schemars(description = "active or disabled")]
    pub status: Option<UptimeMonitorStatus>,
    #[schemars(description = "Config fields to change")]
    pub config: Option<UptimeConfigInput>,
}

/// A monitor that just went down: reported once per incident as an issue
/// event, Sentry's `uptime_domain_failure` occurrence.
#[derive(Debug, Clone)]
pub struct UptimeFailure {
    pub project_id: i32,
    pub monitor_id: uuid::Uuid,
    pub url: String,
    pub environment: String,
    /// The failing check's reason.
    pub reason: String,
    pub occurred_at: DateTime<Utc>,
}

/// The `issues.issue_type` of an outage's issue: Sentry's
/// `uptime_domain_failure` group type. Like Sentry's
/// (`enable_auto_resolve = False`), such an issue is never resolved by age:
/// an outage sends one event, so it would age out while still down.
pub const UPTIME_ISSUE_TYPE: &str = "uptime_domain_failure";

/// The grouping key of every outage issue starts with this.
pub const FINGERPRINT_PREFIX: &str = "uptime:";

impl UptimeFailure {
    /// One fingerprint per monitor: every incident of a monitor lands in the
    /// same issue, which regresses when it goes down again.
    pub fn fingerprint(monitor_id: uuid::Uuid) -> String {
        format!("{FINGERPRINT_PREFIX}{monitor_id}")
    }

    /// The synthetic error event that carries the incident through the
    /// regular digest: grouping, issue creation, regressions and alerts.
    pub fn to_event(&self, event_id: uuid::Uuid) -> serde_json::Value {
        serde_json::json!({
            "event_id": event_id.simple().to_string(),
            "timestamp": self.occurred_at.timestamp() as f64,
            "platform": "other",
            "level": "error",
            "environment": self.environment,
            "transaction": self.url,
            "fingerprint": [Self::fingerprint(self.monitor_id)],
            "exception": {"values": [{
                "type": format!("Downtime detected for {}", self.url),
                "value": self.reason,
                "mechanism": {"type": "uptime_monitor", "handled": false},
            }]},
            "tags": {
                "uptime.monitor_id": self.monitor_id.to_string(),
                "url": self.url,
            },
        })
    }
}

/// The result of a check, as `UptimeCheckResponse.status` holds it.
#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum UptimeCheckStatus {
    Success,
    Failure,
}

/// Why a check failed, Sentry's `CheckStatusReasonType`.
#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum UptimeCheckReason {
    Timeout,
    DnsError,
    TlsError,
    ConnectionError,
    RedirectError,
    /// A non-2xx answer, or one that failed the monitor's assertion.
    Failure,
    /// An answer the assertion could not be evaluated on, such as a body
    /// that is not JSON.
    AssertionEvaluationError,
}

/// One check, as the dashboard reads it: Sentry's uptime check entry.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct UptimeCheckResponse {
    pub id: uuid::Uuid,
    #[cfg_attr(feature = "openapi", schema(value_type = UptimeCheckStatus))]
    pub status: String,
    /// `timeout`, `dns_error`, `tls_error`, `connection_error`,
    /// `redirect_error`, `failure` or `assertion_evaluation_error`; null on
    /// success.
    #[cfg_attr(feature = "openapi", schema(value_type = Option<UptimeCheckReason>, required))]
    pub status_reason_type: Option<String>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub status_reason: Option<String>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub http_status_code: Option<i32>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub duration_ms: Option<i64>,
    /// The trace of the `sentry-trace` header the request carried.
    pub trace_id: String,
    pub scheduled_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}
