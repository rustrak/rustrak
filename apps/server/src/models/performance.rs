//! What the performance overview and the slow queries pages read: the
//! project's figures over a window, where its time goes, and its database
//! statements grouped by shape.

use chrono::{DateTime, Utc};
use serde::Serialize;
use uuid::Uuid;

use super::TransactionTimeseriesPoint;

/// How the project's transactions did over one window.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PerformanceFigures {
    /// Transactions in the window.
    pub count: i64,
    /// How many of them failed: a trace status other than `ok`, `cancelled`
    /// and `unknown`.
    pub failures: i64,
    /// Transactions per minute over the window.
    pub per_minute: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub avg_ms: f64,
    /// Every transaction's duration added up.
    pub total_ms: f64,
}

/// The project's figures over the window and the one of the same length
/// before it, and how they moved bucket by bucket.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct PerformanceOverview {
    pub current: PerformanceFigures,
    /// The window of the same length just before; null when it reaches past
    /// the 90 days transactions are read over.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub previous: Option<PerformanceFigures>,
    /// Every bucket of the window, oldest first, empty ones included.
    pub points: Vec<TransactionTimeseriesPoint>,
}

/// Time in milliseconds, by what the transactions spent it on. The parts add
/// up to the transactions' duration.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TimeByCategory {
    /// Database spans (`db`, `db.*`).
    pub database_ms: f64,
    /// Outgoing HTTP requests (`http.client`).
    pub http_ms: f64,
    /// Cache reads and writes (`cache.*`), less the database and HTTP time
    /// inside them.
    pub cache_ms: f64,
    /// Template rendering (`template.*`), less the database, HTTP and cache
    /// time inside it.
    pub view_ms: f64,
    /// The rest: the application's own code, and spans of no category above.
    pub other_ms: f64,
}

/// One bucket of the time breakdown.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TimeBreakdownPoint {
    pub bucket: DateTime<Utc>,
    /// Transactions that ended in the bucket.
    pub count: i64,
    /// Their duration added up, split by category.
    pub time: TimeByCategory,
}

/// Where the transactions' time goes, over the window and bucket by bucket.
///
/// Measured on up to 2000 transactions in all, spread over the buckets and
/// picked at random, and scaled to all of them: `sampled` of `count`. A
/// transaction made from a streamed segment's root has no spans of its own,
/// so its time counts as `other_ms`.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct TimeBreakdown {
    /// Transactions in the window.
    pub count: i64,
    /// How many of them were read span by span. Each bucket reads up to its
    /// share of the 2000 (80 an hour over 24 hours), so a busy bucket is
    /// sampled even when the window holds fewer.
    pub sampled: i64,
    /// The window's time, split by category.
    pub time: TimeByCategory,
    /// Every bucket of the window, oldest first, empty ones included.
    pub points: Vec<TimeBreakdownPoint>,
}

/// A database statement as it runs with different values: every call whose
/// SQL differs only by its values, in the window.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SlowQuery {
    /// The shape's id: what the query's own page is addressed by.
    pub id: String,
    /// The statement with its values replaced by `?`.
    pub query: String,
    /// The span operation it was recorded under, the most frequent one.
    pub op: String,
    pub calls: i64,
    /// Calls per minute over the window.
    pub per_minute: f64,
    /// Every call's duration added up.
    pub total_ms: f64,
    pub mean_ms: f64,
    /// The slowest call.
    pub max_ms: f64,
    /// Its share, 0 to 1, of the time every database call took in the window.
    pub impact: f64,
}

/// An endpoint or job a statement runs in.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SlowQueryEndpoint {
    pub transaction_name: String,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub op: Option<String>,
    /// How often the statement ran in it.
    pub calls: i64,
    /// How many of its transactions ran the statement at least once.
    pub transactions: i64,
    /// The statement's time in it.
    pub total_ms: f64,
    /// Its share, 0 to 1, of the statement's time.
    pub share: f64,
}

/// One of the slowest calls of a statement.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SlowQuerySample {
    /// The span's row id.
    pub span_id: Uuid,
    /// The transaction it ran in; null for a span streamed on its own.
    #[cfg_attr(feature = "openapi", schema(required))]
    pub transaction_id: Option<Uuid>,
    #[cfg_attr(feature = "openapi", schema(required))]
    pub transaction_name: Option<String>,
    pub duration_ms: f64,
    pub start_timestamp: DateTime<Utc>,
}

/// One bucket of a statement's trend.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SlowQueryPoint {
    pub bucket: DateTime<Utc>,
    pub calls: i64,
    pub mean_ms: f64,
    pub p95_ms: f64,
}

/// One statement shape: its figures, a statement as it ran, its trend, the
/// endpoints and jobs it runs in and its slowest calls.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "openapi", derive(utoipa::ToSchema))]
pub struct SlowQueryDetail {
    pub summary: SlowQuery,
    pub p50_ms: f64,
    pub p95_ms: f64,
    /// The slowest call's statement, values and all.
    pub sample: String,
    /// Every bucket of the window, oldest first, empty ones included.
    pub points: Vec<SlowQueryPoint>,
    /// The endpoints and jobs it runs in, the most time first. A call
    /// streamed in a segment has no transaction and counts in none.
    pub endpoints: Vec<SlowQueryEndpoint>,
    /// Its slowest calls, the slowest first.
    pub samples: Vec<SlowQuerySample>,
}
