//! Session replays as the API shows them.

use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

/// One session replay, its segments summed up.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct Replay {
    #[serde(skip)]
    pub project_id: i32,
    /// The SDK's replay id. Not always an RFC 4122 UUID, like an event id.
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub id: Uuid,
    pub started_at: DateTime<Utc>,
    pub finished_at: DateTime<Utc>,
    /// Seconds from the first event recorded to the last.
    #[sqlx(skip)]
    pub duration: i64,
    pub segment_count: i32,
    /// Errors sent while it was recording.
    pub count_errors: i64,
    /// Clicks nothing answered, rage clicks included.
    pub count_dead_clicks: i64,
    /// Clicks nothing answered, clicked 5 times or more.
    pub count_rage_clicks: i64,
    /// Pages or screens it went through.
    pub count_urls: i32,
    /// From 1 to 10, how much happened in it: its errors and pages, as
    /// Sentry weighs them.
    #[sqlx(skip)]
    pub activity: i64,
    /// The first URL it recorded.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub url: Option<String>,
    /// Who: their email, else their username, id or IP address.
    #[serde(rename = "user")]
    #[cfg_attr(feature = "openapi", schema(required))]
    pub user_label: Option<String>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub browser: Option<String>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub os: Option<String>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub release: Option<String>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub environment: Option<String>,
}

/// A transaction of a trace a replay names, for its Trace tab.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ReplayTransaction {
    pub id: Uuid,
    /// The SDK's id, which need not be an RFC 4122 UUID.
    #[cfg_attr(feature = "openapi", schema(value_type = String))]
    pub event_id: Uuid,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub trace_id: Option<String>,
    pub transaction_name: String,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub op: Option<String>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub status: Option<String>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub start_timestamp: Option<DateTime<Utc>>,
    pub timestamp: DateTime<Utc>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub duration_ms: Option<f64>,
}

/// A key of a replay's tags and every value it took across its segments.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ReplayTag {
    pub key: String,
    pub values: Vec<String>,
}

/// An element clicks went unanswered on, across a project's replays.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ReplaySelector {
    /// The element as the SDK names it: `button#pay.primary`.
    pub dom_element: String,
    pub count_dead_clicks: i64,
    pub count_rage_clicks: i64,
}

/// The values a project's replays hold, for the list's filters to offer.
#[derive(Debug, Clone, Default, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ReplayFacets {
    pub browser: Vec<String>,
    pub os: Vec<String>,
    pub environment: Vec<String>,
    pub release: Vec<String>,
}

/// An error recorded during a replay, as its timeline marks it.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct ReplayError {
    /// The event's row id, the one its page is addressed by.
    pub id: Uuid,
    pub issue_id: Uuid,
    pub timestamp: DateTime<Utc>,
    pub level: String,
    pub calculated_type: String,
    pub calculated_value: String,
}

impl Replay {
    pub(crate) fn with_duration(mut self) -> Self {
        self.activity =
            ((self.count_errors * 25 + i64::from(self.count_urls) * 5) / 10).clamp(1, 10);
        self.duration = (self.finished_at - self.started_at).num_seconds().max(0);
        self
    }
}
